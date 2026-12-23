"""Check of ``paseka doctor`` of the static musl release build in job ``budgets-1``.

``python3 ci/doctor_run.py PASEKA WORKDIR`` serves the fake C1, C6 and C4G daemons of
``ci/status_run.py`` on Unix sockets under WORKDIR, a loopback fake Bot API and a fake
``systemctl`` first on ``PATH`` whose system manager holds the engine's system unit of this
config (``--profile system``), another account's proxy socket and the root helper, and whose user
manager, as the real one, answers only with ``XDG_RUNTIME_DIR`` set (to a scratch one), writes a
synthetic ``paseka.toml`` naming them, an executable stand-in ``engine.web_helper``,
``engine.web_base_url`` and ``engine.web_store``, as an install writes them, so no ``web`` line
warns, and, under a scratch ``HOME``, the qb gateway config
``deploy/bootstrap.sh`` writes (``.config/qb/gateway.toml`` with login ``anthropic-1`` and its
credential file, plus qb's floats, a quoted key in a table name, dotted tables and an inline
table, ADR-0136), and runs ``PASEKA doctor --config`` four times: all ok with exit 0 and the ``qb``
line naming route ``main`` ready and the login's credential present; the credential file moved
away while the gateway still reads route ``main`` ``ready``, as on a fresh install before
``qb login`` (ADR-0121), which must give exactly the ``qb`` FAIL line saying the model is not
connected and naming the sign-in by URL and code (``--qb-code-file -`` of the root record's copy
of the install) first and ``qb login`` for a terminal last, and exit 1; the gateway answering route
``main`` ``unavailable``, as after a turn without the credential, which must give exactly the
``qb`` FAIL line naming both the same way and exit 1; then with the system engine ``inactive``,
the fake gateway stopped (its socket file left, nobody listening) and ``getMe`` answered 401,
which must give exactly the ``units`` (naming the system engine and its ``journalctl -u``),
``sockets`` (``qb.socket`` refused), ``qb`` and ``bot`` FAIL lines and exit 1. Every run's ``hive``
line is ``ok``: no hive and no ``hive.toml`` under the scratch HOME (ADR-0158). The fake Bot API
also stands for GitHub's release API (``PASEKA_GITHUB_API``), and every run's ``update`` line is
``ok`` (ADR-0153): the healthy run, without ``bootstrap.channel`` beside the config, names the
release ``releases/latest`` answers on channel stable, the run without the credential, with
``nightly`` in ``bootstrap.channel``, the newest release of the listing, the run with route
``main`` unavailable, ``releases/latest`` answering 404 as before a first stable release, that
newest release on channel stable with the fallback said, each as out and newer than the build's
``paseka --version`` (or, for a build that is not a release, as the newest release), and the
last run, the API answering 500, ``not checked`` with the status. Every run ends
with one line per connector of
``CONNECTORS``, the registry's names in its order, each ``ok`` and not connected, with what it
adds and how to connect it: no stash under the scratch HOME (ADR-0159). The token must appear in
no output.
"""

from __future__ import annotations

import json
import os
import re
import socket
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from annotations import annotate
from status_run import ANSWERS, Failure, serve

TOKEN = "123456:synthetic-doctor-token"
STEPS = " (the steps are on the dashboard's Settings -> Connectors)"
# The connector registry `paseka_stash::connectors::CONNECTORS` in its order: name, the line of
# its check on an empty stash, then what it adds and how to connect it.
CONNECTORS = {
    "garmin": "not connected: no GARMIN_API_KEY in the stash; adds steps, workouts, weigh-ins and "
              "nights from Garmin Connect: turn the plugin on with paseka plugin enable garmin and "
              "send the bot /secret with the name GARMIN_API_KEY and a Personal API key from "
              "Garmin Connect (Settings -> Personal API)",
    "exa": "not connected: no EXA_API_KEY in the stash; adds web search and page reading for the "
           "agent (web_search, web_extract): send the bot /secret with the name EXA_API_KEY and a "
           "key from https://exa.ai",
    "groq": "not connected: no GROQ_API_KEY in the stash; adds speech to text of voice messages: "
            "send the bot /secret with the name GROQ_API_KEY and a Groq API key",
    "github": "not connected: no GITHUB_TOKEN in the stash; adds GitHub for the agent, within the "
              "token's rights: send the bot /secret with the name GITHUB_TOKEN and a personal "
              "access token" + STEPS,
    "cloudflare": "not connected: no CLOUDFLARE_API_TOKEN in the stash; adds Cloudflare for the "
                  "agent, within the token's rights, and R2 backups: send the bot /secret with the "
                  "name CLOUDFLARE_API_TOKEN and an API token" + STEPS,
    "google": "not connected: no GOOGLE_OAUTH_CLIENT in the stash, send the bot /secret "
              "GOOGLE_OAUTH_CLIENT with the JSON of a Web application OAuth client from Google "
              "Cloud Console; adds Gmail, Calendar, Drive, Sheets, Docs, Contacts and Tasks for "
              "the agent" + STEPS,
}
# The qb FAIL line's sign-in: by URL and code through the root record's copy of the install first,
# then the command for a terminal of the account, which ends the line.
QB_CODE = "sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -"
QB_TERMINAL = ("run as this account: stty -echo; qb login --config $HOME/.config/qb/gateway.toml "
               "anthropic-1 && XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user reload "
               "qb-gateway.service; stty echo")
CHECKS = ["kernel", "systemd", "units", "sockets", "qb", "hive", "bot", "update", *CONNECTORS]
# The release API of the fake GitHub: the release GitHub marks latest, the listing's newest one.
RELEASES = "/repos/pasekahq/paseka/releases"
STABLE = "v999.0.0"
NIGHTLY = "v999.1.0-nightly.20261209"
# A Saturday's day release, created after the night's nightly and so listed before it, though lower.
DAY = "v999.0.0"
UPGRADE = "rerun the install command to upgrade (docs/install.md, Upgrade)"
NOT_CONNECTED = [f"ok {name}: {line}" for name, line in CONNECTORS.items()]
SHOW = ("show --property=Id --property=User --property=SocketUser --property=Environment "
        "--no-pager paseka-engine.service paseka-priv.service paseka-qb-proxy.socket")
SYSTEMCTL = """#!/bin/sh
case "$1:${XDG_RUNTIME_DIR:-}" in
  --user:@RUNTIME@) ;;
  --user:*) echo 'Failed to connect to bus: No medium found' >&2; exit 1 ;;
esac
case "$*" in
  --version) echo 'systemd 255 (255.4-1ubuntu8)'; echo '+PAM +AUDIT' ;;
  '--user list-unit-files --no-legend --no-pager')
    echo 'paseka-inbox.service enabled enabled'
    echo 'paseka-tg.service enabled enabled'
    echo 'paseka-engine.service disabled enabled'
    echo 'paseka-night.service static -' ;;
  '--user is-active paseka-inbox.service paseka-tg.service') echo active; echo active ;;
  'list-unit-files --no-legend --no-pager')
    echo 'paseka-engine.service enabled enabled'
    echo 'paseka-priv.service enabled enabled'
    echo 'paseka-qb-proxy.service static -'
    echo 'paseka-qb-proxy.socket enabled enabled'
    echo 'ssh.service enabled enabled' ;;
  '@SHOW@')
    printf 'Id=paseka-engine.service\nUser=doctor\nSocketUser=\nEnvironment=PASEKA_CONFIG=@CONFIG@ XDG_RUNTIME_DIR=/run/user/1\n\n'
    printf 'Id=paseka-priv.service\nUser=\nSocketUser=\nEnvironment=\n\n'
    printf 'Id=paseka-qb-proxy.socket\nUser=\nSocketUser=someone-else\nEnvironment=\n' ;;
  'is-active paseka-engine.service paseka-priv.service')
    cat '@STATE@'; echo active
    grep -qx active '@STATE@' || exit 3 ;;
  *) echo "fake systemctl: unexpected arguments: $*" >&2; exit 64 ;;
esac
"""


class BotApi(BaseHTTPRequestHandler):
    """Answers ``getMe`` of ``TOKEN`` with the bot, or 401 once ``refuse`` is set, and stands for
    GitHub's release API: ``releases/latest`` names ``STABLE`` (404 once ``no_stable`` is set,
    as before a first stable release), ``releases?per_page=30`` lists ``NIGHTLY`` after a day's release ``DAY``,
    which the API lists first for it was created last, and both answer
    500 once ``api_down`` is set."""

    refuse = False
    no_stable = False
    api_down = False

    def answer(self) -> None:
        length = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(length)
        if self.path in (f"{RELEASES}/latest", f"{RELEASES}?per_page=30"):
            if BotApi.api_down:
                status, body = 500, {"message": "Server Error"}
            elif self.path.endswith("/latest"):
                status, body = ((404, {"message": "Not Found"}) if BotApi.no_stable
                                else (200, {"tag_name": STABLE, "prerelease": False}))
            else:
                status, body = 200, [{"tag_name": DAY, "prerelease": False},
                                     {"tag_name": NIGHTLY, "prerelease": True}]
        elif self.path != f"/bot{TOKEN}/getMe":
            status, body = 404, {"ok": False, "error_code": 404, "description": "Not Found"}
        elif BotApi.refuse:
            status, body = 401, {"ok": False, "error_code": 401, "description": "Unauthorized"}
        else:
            status, body = 200, {"ok": True,
                                 "result": {"id": 7, "is_bot": True, "username": "doctor_bot"}}
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = answer
    do_POST = answer

    def log_message(self, *args: object) -> None:
        pass


def signs_in(line: str) -> bool:
    """Whether a qb FAIL line names the sign-in by URL and code before the terminal command,
    which ends it."""
    return line.endswith(QB_TERMINAL) and "by URL and code: run the install again as root" in line \
        and 0 <= line.find(QB_CODE) < line.find(QB_TERMINAL)


def check_of(line: str) -> str:
    """The check a doctor line names: the word after ``ok`` or ``FAIL``."""
    words = line.split(" ", 2)
    if len(words) < 2 or words[0] not in ("ok", "FAIL") or not words[1].endswith(":"):
        raise Failure(f"not a doctor line: {line!r}")
    return words[1][:-1]


def update_line(identity: str, tag: str, on: str) -> str:
    """The ``update`` line of a build ``identity`` (``paseka --version``) when the newest release
    on ``on`` (``channel stable`` and the like) is ``tag``, newer than any release identity."""
    described = re.fullmatch(r"(v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)-(\d+)-g[0-9a-f]+(-dirty)?",
                             identity)
    if described is None:
        return (f"ok update: this build {identity} is not a release; the newest release on {on} "
                f"is {tag}")
    exact = described.group(2) == "0" and described.group(3) is None
    shown = described.group(1) if exact else identity
    return f"ok update: {tag} is out on {on}, newer than the installed {shown}; {UPGRADE}"


def doctor(paseka: str, config: Path, env: dict[str, str]) -> tuple[int, list[str]]:
    """The exit status and stdout lines of one ``paseka doctor``; no token in any output."""
    done = subprocess.run([paseka, "doctor", "--config", str(config)], capture_output=True,
                          text=True, check=False, timeout=120, env=env)
    for name, text in (("stdout", done.stdout), ("stderr", done.stderr)):
        if TOKEN in text or TOKEN.split(":", 1)[1] in text:
            raise Failure(f"the token is in the {name} of paseka doctor")
    if done.stderr:
        raise Failure(f"paseka doctor wrote to stderr: {done.stderr.strip()}")
    lines = done.stdout.splitlines()
    names = [check_of(line) for line in lines]
    if names != CHECKS:
        raise Failure(f"checks {names}, expected {CHECKS}: {done.stdout}")
    connectors = lines[-len(NOT_CONNECTED):]
    if connectors != NOT_CONNECTED:
        raise Failure(f"the connector lines are {connectors!r}, want {NOT_CONNECTED!r}")
    return done.returncode, lines


def check(paseka: str, work: Path) -> tuple[list[str], list[str]]:
    paths = {name: str(work / f"doctor-{name}.sock") for name in ANSWERS}
    bin_dir = work / "bin"
    bin_dir.mkdir()
    config = work / "doctor.toml"
    engine_state = work / "system-engine.state"
    engine_state.write_text("active\n", encoding="ascii")
    runtime = work / "runtime"
    runtime.mkdir(mode=0o700)
    systemctl = bin_dir / "systemctl"
    systemctl.write_text(SYSTEMCTL.replace("@SHOW@", SHOW).replace("@CONFIG@", str(config))
                         .replace("@STATE@", str(engine_state)).replace("@RUNTIME@", str(runtime)),
                         encoding="ascii")
    systemctl.chmod(0o755)
    web_helper = bin_dir / "paseka-web"
    web_helper.write_text("#!/bin/sh\nexit 0\n", encoding="ascii")
    web_helper.chmod(0o755)
    token = work / "token"
    token.touch(mode=0o600)
    token.write_text(TOKEN + "\n", encoding="ascii")
    bot = ThreadingHTTPServer(("127.0.0.1", 0), BotApi)
    threading.Thread(target=bot.serve_forever, daemon=True).start()
    config.write_text(
        f'[inbox]\nsocket = "{paths["inbox"]}"\n\n'
        f'[engine]\nc6_socket = "{paths["engine"]}"\nowner_session = "doctor-session"\n'
        f'default_route = "main"\nweb_helper = "{web_helper}"\n'
        f'web_base_url = "https://api.exa.ai"\nweb_store = "{work / "web"}"\n\n'
        f'[qb]\nsocket = "{paths["qb"]}"\n\n'
        f'[telegram]\ntoken_file = "{token}"\n'
        f'base_url = "http://127.0.0.1:{bot.server_address[1]}/bot"\n',
        encoding="utf-8",
    )
    home = work / "home"
    qbconf = home / ".config" / "qb"
    (qbconf / "credentials").mkdir(parents=True, mode=0o700)
    credential = qbconf / "credentials" / "anthropic-1.json"
    credential.write_text("{}\n", encoding="ascii")
    credential.chmod(0o600)
    (qbconf / "gateway.toml").write_text(
        f'socket = "{paths["qb"]}"\nqbd_socket = "/run/qb/qb.sock"\n'
        f'qbd_bearer_file = "{qbconf}/credentials/qbd-bearer"\n\n'
        f'[[logins]]\nname = "anthropic-1"\nkind = "oauth_anthropic"\ncredentials = "{credential}"\n'
        # qb's own floats (a spend cap, a price), which doctor reads (ADR-0136).
        'spend_cap = 10.0\ninput_price = 4.0\n\n'
        '[[routes]]\nalias = "main"\nrole = "paseka"\ndifficulty = 1\n\n'
        # qb's other TOML forms: a quoted key in a table name, an inline table, a dotted
        # array of tables and a dotted table, which doctor skips (ADR-0136 section 5).
        '[prices."m"]\ninput = 3.0\ncache_read = 0.3\n\n'
        '[fronts]\nmodels = { "m-2026" = "main" }\nlisten = "127.0.0.1:18080"\n\n'
        '[[fronts.clients]]\nname = "client-a"\ntoken_file = "client-a.token"\n'
        'routes = ["main"]\n\n'
        '[fronts.messages]\nvendor = "vendor-a"\n',
        encoding="utf-8",
    )
    env = dict(os.environ, PATH=f"{bin_dir}:{os.environ.get('PATH', '/usr/bin:/bin')}",
               HOME=str(home), XDG_RUNTIME_DIR=str(runtime),
               PASEKA_GITHUB_API=f"http://127.0.0.1:{bot.server_address[1]}")
    said = subprocess.run([paseka, "--version"], capture_output=True, text=True, check=True,
                          timeout=30, env=env).stdout.strip()
    identity = said.removeprefix("paseka ")
    channel = work / "bootstrap.channel"
    for name in ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"):
        env.pop(name, None)
    listeners = {}
    try:
        for name, answers in ANSWERS.items():
            listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            listeners[name] = listener
            listener.bind(paths[name])
            listener.listen(8)
            threading.Thread(target=serve, args=(listener, answers), daemon=True).start()
        code, green = doctor(paseka, config, env)
        failed = [line for line in green if not line.startswith("ok ")]
        if code != 0 or failed:
            raise Failure(f"the healthy run exited {code} with {failed}")
        if green[6] != "ok bot: getMe @doctor_bot":
            raise Failure(f"the bot line of the healthy run is {green[6]!r}")
        # No hive under the scratch HOME and no hive.toml (ADR-0158), while engine.detach_after
        # keeps its default (ADR-0140).
        if green[5] != ("ok hive: not installed, no hive.toml, so a long owner turn never moves to "
                        "the background though engine.detach_after is on; set the hive up with "
                        "profile full of deploy/bootstrap.sh, or set engine.detach_after = 0 in "
                        "paseka.toml"):
            raise Failure(f"the hive line of the healthy run is {green[5]!r}")
        want = ("ok units: 4 enabled, all active: paseka-inbox.service, paseka-tg.service, "
                "system paseka-engine.service, system paseka-priv.service")
        if green[2] != want:
            raise Failure(f"the units line of the healthy run is {green[2]!r}, want {want!r}")
        # No bootstrap.channel beside the config: channel stable, the release GitHub marks latest.
        want = update_line(identity, STABLE, "channel stable")
        if green[7] != want:
            raise Failure(f"the update line of the healthy run is {green[7]!r}, want {want!r}")
        if not green[4].endswith(", route main ready vendor-a/model-a, credential of login "
                                 "anthropic-1 present"):
            raise Failure(f"the qb line of the healthy run is {green[4]!r}")
        # A fresh install before qb login: the gateway reads the login that was never signed in
        # ready, but its credential file does not exist (ADR-0121).
        away = credential.with_name("anthropic-1.json.away")
        credential.rename(away)
        # This run's install follows channel nightly: the newest release, pre-releases included.
        channel.write_text("nightly\n", encoding="ascii")
        try:
            code, fresh = doctor(paseka, config, env)
        finally:
            away.rename(credential)
            channel.unlink()
        want = update_line(identity, NIGHTLY, "channel nightly")
        if fresh[7] != want:
            raise Failure(f"the update line on channel nightly is {fresh[7]!r}, want {want!r}")
        failed = [line for line in fresh if line.startswith("FAIL ")]
        if code != 1 or [check_of(line) for line in failed] != ["qb"] or \
                ", route main ready vendor-a/model-a, but the model is not connected: login " \
                f"anthropic-1 has no credential at {credential} (qb login not done)" not in failed[0] or \
                not signs_in(failed[0]):
            raise Failure(f"the run with route main ready and no credential exited {code} with "
                          f"{failed}")
        green.append("")
        green.extend(fresh)
        # Before qb login the gateway's login is unusable: qbd marks it auth_dead at the first
        # turn and the route reads unavailable.
        routes = ANSWERS["qb"]["GET /v1/model/routes"]
        ANSWERS["qb"]["GET /v1/model/routes"] = {"routes": [
            {"alias": "main", "state": "unavailable", "vendor": "vendor-a", "model": "model-a"}]}
        # No stable release yet: channel stable takes the newest release of any channel.
        BotApi.no_stable = True
        try:
            code, unsigned = doctor(paseka, config, env)
        finally:
            ANSWERS["qb"]["GET /v1/model/routes"] = routes
            BotApi.no_stable = False
        want = update_line(identity, NIGHTLY, "channel stable (no stable release yet, so the newest "
                                              "release of any channel)")
        if unsigned[7] != want:
            raise Failure(f"the update line without a stable release is {unsigned[7]!r}, want "
                          f"{want!r}")
        failed = [line for line in unsigned if line.startswith("FAIL ")]
        if code != 1 or [check_of(line) for line in failed] != ["qb"] or \
                "route main is unavailable" not in failed[0] or not signs_in(failed[0]):
            raise Failure(f"the run with route main unavailable exited {code} with {failed}")
        green.append("")
        green.extend(unsigned)
        engine_state.write_text("inactive\n", encoding="ascii")
        # A shutdown stops the listening; a bare close would leave a blocked accept holding it.
        stopped = listeners.pop("qb")
        stopped.shutdown(socket.SHUT_RDWR)
        stopped.close()
        BotApi.refuse = True
        BotApi.api_down = True
        code, red = doctor(paseka, config, env)
        want = f"ok update: not checked: {env['PASEKA_GITHUB_API']}{RELEASES}/latest: HTTP 500"
        if red[7] != want:
            raise Failure(f"the update line with the release API down is {red[7]!r}, want {want!r}")
        failed = [check_of(line) for line in red if line.startswith("FAIL ")]
        if code != 1 or failed != ["units", "sockets", "qb", "bot"]:
            raise Failure(f"the run without qb, the system engine inactive and with a refused "
                          f"token exited {code} with FAIL lines of {failed}: {red}")
        for line, words in ((red[2], ("system paseka-engine.service (inactive)",
                                      "journalctl -u paseka-engine.service")),
                            (red[3], (f"qb.socket {paths['qb']}: connect: Connection refused",))):
            if not all(word in line for word in words) or "--user -u paseka-engine" in line:
                raise Failure(f"{line!r} does not name {words}")
    finally:
        for listener in listeners.values():
            listener.close()
        bot.shutdown()
        bot.server_close()
    return green, red


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: doctor_run.py PASEKA WORKDIR", file=sys.stderr)
        return 2
    try:
        green, red = check(argv[0], Path(argv[1]))
    except (Failure, OSError, subprocess.SubprocessError) as e:
        annotate("error", "paseka doctor", str(e))
        return 1
    annotate("notice", "paseka doctor",
             "healthy, exit 0, then route main ready without the login's credential, exit 1, "
             "then route main unavailable, exit 1:\n" + "\n".join(green)
             + "\n\nsystem engine inactive, gateway stopped and token refused, exit 1:\n"
             + "\n".join(red))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
