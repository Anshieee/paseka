"""The canary of deploy/canary/paseka-canary.py on a disposable install (ADR-0153, amendment of
2026-12-08): its two red nights, then its green one.

``python3 ci/canary_run.py FROM TARGET CACHE WORKDIR`` runs as an account with password-less sudo
under the runner's real systemd, with the fakes of ``ci/upgrade_run.py`` (GitHub and its API, the
model vendor, the Telegram Bot API) on loopback. FROM and TARGET are two published releases, FROM
older; the fake GitHub lists TARGET as the newest release and serves the assets of both.

1. FROM installed as its owner installs it (``upgrade_run.install``), every unit active and
   ``paseka doctor`` passing; the account gets password-less sudo, as the canary's root mode needs
   on the owner's host, ``backup.toml`` with ``canary`` among ``keep_tags``, a manifest of
   ``backup.d`` that adds a root's directory to the snapshot, and the canary's script and units by
   ``paseka-canary install``.
2. The red night: ``canary.toml`` names a doctor that fails while TARGET is installed (after
   writing a file under the state directory, which the restore must take away again).
   ``paseka-canary.service`` must then snapshot, update to TARGET, find the doctor red, restore the
   snapshot, install FROM again and pass the real doctor: report ``restored``, FROM installed, the
   file written before the snapshot there and the one written after it gone (kept in the replaced
   directory), the root's directory untouched and named in the report, every unit active, the
   snapshot tagged ``canary``.
3. The night of a failed install: the install of TARGET stops the engine and exits 1. The report
   is ``restored`` again, FROM installed and every unit active, the engine too.
4. The green night: the real doctor; the service updates to TARGET and keeps it (report
   ``updated``), and only the new snapshot keeps the tag ``canary``.
5. The morning: ``paseka-canary-report.service`` publishes the report to the owner inbox once.

Exit 0 when every check passed.
"""

from __future__ import annotations

import http.server
import json
import re
import sys
import threading
import time
from pathlib import Path

import upgrade_run as up
from annotations import annotate
from inbox_load import Failure

ROOT = up.ROOT
CANARY = ROOT / "deploy/canary"
# A directory of root's in the snapshot: the account can read it and may not replace it.
ROOT_DIR = "/etc/paseka-canary-root"


def routes_of(cache: Path, tag: str) -> dict:
    """The fake GitHub's downloads of ``tag``: its assets, qb at its pins and its source archive."""
    up.TAG = tag
    up.fetch_tag()
    routes = up.baseline(cache)
    routes[f"{up.REPO}/archive/refs/tags/{tag}.tar.gz"] = up.tag_source()
    return routes


def write_as_account(path: str, text: str, mode: str = "0600") -> None:
    done = up.as_account("sh", "-c", f'umask 077 && mkdir -p "$(dirname "$1")" && cat > "$1" && chmod {mode} "$1"',
                         "sh", path, stdin=text.encode())
    if done.returncode != 0:
        raise Failure(f"write {path}: {done.stderr.strip()}")


def identity() -> str:
    text = up.root_read(f"{up.paths()['bin']}/paseka-install.record")
    return next((x.split(" ", 1)[1] for x in text.splitlines() if x.startswith("identity ")), "")


def last_report() -> dict:
    _, home = up.account()
    return json.loads(up.root_read(f"{home}/.local/state/paseka-canary/last.json"))


def canary_snapshots() -> list[dict]:
    _, home = up.account()
    done = up.as_account("restic", "-r", f"{home}/.local/share/paseka-backup/repo", "--password-file",
                         f"{home}/.local/share/paseka-backup/password", "snapshots", "--json", "--tag", "canary")
    if done.returncode != 0:
        raise Failure(f"restic snapshots --tag canary: {done.stderr.strip()[-300:]}")
    return json.loads(done.stdout or "[]")


def night(title: str) -> dict:
    """One run of paseka-canary.service as its timer starts it; its report."""
    done = up.as_account("systemctl", "--user", "start", "paseka-canary.service", timeout=3000)
    journal = up.as_account("journalctl", "--user", "-u", "paseka-canary.service", "--no-pager", "-o", "cat",
                            "-n", "200")
    up.show(f"{title}: paseka-canary.service", journal)
    report = last_report()
    up.info(f"{title}: exit {done.returncode}, report {json.dumps(report)[:1500]}")
    return report


def run(cache: Path, work: Path, source: str, target: str) -> int:
    started = time.monotonic()
    for command in (("sysctl", "-w", "net.ipv4.ip_unprivileged_port_start=443"), ("tee", "-a", "/etc/hosts")):
        done = up.sudo(*command, stdin=f"127.0.0.9 {' '.join(up.VENDOR_HOSTS)}\n".encode())
        if done.returncode != 0:
            raise Failure(f"sudo {' '.join(command)}: {done.stderr.strip()}")
    routes = routes_of(cache, target)
    routes |= routes_of(cache, source)
    base = up.serve(routes)
    listing = json.dumps([{"tag_name": target, "prerelease": True}, {"tag_name": source, "prerelease": True}])
    up.GitHub.routes[f"/repos{up.REPO}/releases?per_page=30"] = listing.encode()
    # releases?per_page=1 and releases/latest stay FROM's, which FROM's own install takes; the canary
    # names its release with --tag.
    real = (ROOT / "deploy/bootstrap.sh").read_bytes()
    up.GitHub.routes["/canary/bootstrap.sh"] = real
    # The install of TARGET cut short with the engine stopped, the real one for every other release.
    up.GitHub.routes["/canary/failing-bootstrap.sh"] = f"""case " $* " in
*" --tag {target} "*)
  runuser -u {up.ACCOUNT} -- env XDG_RUNTIME_DIR="/run/user/$(id -u {up.ACCOUNT})" \\
    systemctl --user stop paseka-engine.service
  echo "the canary test's failing install of {target}" >&2
  exit 1 ;;
esac
""".encode() + real
    vendor = http.server.ThreadingHTTPServer(up.VENDOR, up.Vendor)
    vendor.daemon_threads = True
    threading.Thread(target=vendor.serve_forever, daemon=True).start()
    api = up.BotApi()
    threading.Thread(target=api.serve_forever, daemon=True).start()
    token = up.make_account(work, api.server_port, routes[f"{up.REPO}/releases/download/{source}/{up.ASSET}"])
    checks = up.Checks()

    def installed(tag: str) -> str:
        if not identity().startswith(f"{tag}-"):
            raise Failure(f"the install runs {identity()}, not {tag}")
        return identity()

    if not checks.run(f"{source}: install as root, profile full, qb signed in", lambda: up.install(base, token, work)):
        return 1
    units = up.enabled()
    checks.run(f"{source}: every unit active", lambda: up.healthy(units, 120))
    checks.run(f"{source}: paseka doctor", lambda: up.doctor(120))
    if not checks.run(f"{source}: the install record names it", lambda: installed(source)):
        return 1
    _, home = up.account()
    state = f"{home}/.local/state/paseka"

    def setup() -> str:
        done = up.sudo("tee", f"/etc/sudoers.d/{up.ACCOUNT}", stdin=f"{up.ACCOUNT} ALL=(ALL) NOPASSWD:ALL\n".encode())
        if done.returncode != 0 or up.sudo("chmod", "0440", f"/etc/sudoers.d/{up.ACCOUNT}").returncode != 0:
            raise Failure(f"sudoers: {done.stderr.strip()}")
        write_as_account(f"{home}/.config/paseka/backup.toml", '[retention]\nkeep_tags = ["canary"]\n')
        write_as_account(f"{home}/.config/paseka/backup.d/10-root.toml",
                         f'[[state]]\nmodule = "host"\npath = "{ROOT_DIR}"\nkind = "dir"\n')
        made = up.sudo("sh", "-c", f"umask 022 && mkdir {ROOT_DIR} && echo root > {ROOT_DIR}/file")
        if made.returncode != 0:
            raise Failure(f"{ROOT_DIR}: {made.stderr.strip()}")
        copied = up.sudo("install", "-d", "-o", up.ACCOUNT, "-g", up.ACCOUNT, f"{home}/canary-src")
        for name in sorted(p.name for p in CANARY.iterdir() if p.is_file()):
            copied = up.sudo("install", "-o", up.ACCOUNT, "-g", up.ACCOUNT, "-m", "0644", str(CANARY / name),
                             f"{home}/canary-src/{name}")
            if copied.returncode != 0:
                raise Failure(f"install {name}: {copied.stderr.strip()}")
        done = up.as_account("python3", "-I", f"{home}/canary-src/paseka-canary.py", "install")
        up.show("paseka-canary install", done)
        if done.returncode != 0:
            raise Failure(f"paseka-canary install: exit {done.returncode}")
        listed = up.as_account("systemctl", "--user", "list-unit-files", "paseka-canary*", "--no-legend").stdout
        if listed.count("disabled") != 2:
            raise Failure(f"the canary's timers are not installed disabled: {listed}")
        return "sudo for the account, backup.toml keeping tag canary, the script and 4 units installed, none enabled"

    if not checks.run("the canary installed, off", setup):
        return 1
    def off() -> str:
        done = up.as_account(f"{home}/.local/bin/paseka-canary", "run")
        if done.returncode != 0 or "the canary is off" not in done.stdout:
            raise Failure(f"exit {done.returncode}: {done.stdout} {done.stderr}")
        return done.stdout.strip()

    checks.run("without canary.toml the run does nothing", off)

    red_doctor = f"{home}/canary-red-doctor.sh"
    write_as_account(red_doctor, f"""#!/bin/sh
# The canary test's doctor: red while {target} is installed, the real one otherwise.
if grep -qF 'identity {target}-' "$HOME/.local/bin/paseka-install.record"; then
  echo written-after-the-snapshot > "{state}/canary-after-snapshot"
  echo "FAIL synthetic: the canary test's red doctor on {target}"
  exit 1
fi
exec "$HOME/.local/bin/paseka" doctor
""", mode="0700")
    common = (f'[canary]\nenabled = true\nbootstrap = "root"\nbootstrap_url = "{base}/canary/bootstrap.sh"\n'
              f'bootstrap_args = ["--github", "{base}", "--github-api", "{base}"]\ngithub_api = "{base}"\n'
              'candidate_days = []\ndoctor_wait = 120\n')
    write_as_account(f"{home}/.config/paseka/canary.toml", common + f'doctor = ["{red_doctor}"]\n')
    write_as_account(f"{state}/canary-before-snapshot", "written before the snapshot\n")

    red = night("red night")

    def red_checks() -> str:
        found = []
        if red.get("outcome") != "restored":
            raise Failure(f"outcome {red.get('outcome')}: {red.get('summary')}; steps {red.get('steps')}")
        if not identity().startswith(f"{source}-"):
            raise Failure(f"the install runs {identity()}, not {source}")
        found.append(f"report restored, {identity()} installed again")
        check = up.as_account("sh", "-c", f'test -f "{state}/canary-before-snapshot" && '
                              f'test ! -e "{state}/canary-after-snapshot" && '
                              f'ls -d "{state}".before-restore-*/canary-after-snapshot')
        if check.returncode != 0:
            raise Failure(f"the state directory is not the snapshot's: {check.stdout} {check.stderr}")
        found.append(f"the file of before the snapshot kept, the one of after it only in {check.stdout.strip()}")
        left = [s for s in red.get("steps", []) if s.startswith("left in ") and s.endswith(f": {ROOT_DIR}")]
        if not left or up.root_read(f"{ROOT_DIR}/file") != "root\n":
            raise Failure(f"{ROOT_DIR} is not left alone and named: steps {red.get('steps')}")
        found.append(left[0])
        snaps = canary_snapshots()
        if len(snaps) != 1:
            raise Failure(f"{len(snaps)} snapshots tagged canary, not 1")
        found.append(f"snapshot {snaps[0]['short_id']} tagged {snaps[0].get('tags')}")
        return "; ".join(found)

    checks.run(f"red night: {target} restored to {source} from the snapshot", red_checks)
    checks.run("red night: every unit active after the restore", lambda: up.healthy(units, 180))
    checks.run("red night: paseka doctor after the restore", lambda: up.doctor(120))

    write_as_account(f"{home}/.config/paseka/canary.toml",
                     common.replace("/canary/bootstrap.sh", "/canary/failing-bootstrap.sh"))
    failed = night("night of a failed install")

    def failed_checks() -> str:
        if failed.get("outcome") != "restored" or "its install failed" not in failed.get("summary", ""):
            raise Failure(f"outcome {failed.get('outcome')}: {failed.get('summary')}; steps {failed.get('steps')}")
        if not identity().startswith(f"{source}-"):
            raise Failure(f"the install runs {identity()}, not {source}")
        return f"{failed['summary']}; {identity()} installed again"

    checks.run(f"failed install: {target} restored to {source} from the snapshot", failed_checks)
    checks.run("failed install: every unit active after the restore", lambda: up.healthy(units, 180))
    checks.run("failed install: paseka doctor after the restore", lambda: up.doctor(120))

    write_as_account(f"{home}/.config/paseka/canary.toml", common)
    green = night("green night")

    def green_checks() -> str:
        if green.get("outcome") != "updated":
            raise Failure(f"outcome {green.get('outcome')}: {green.get('summary')}; steps {green.get('steps')}")
        if not identity().startswith(f"{target}-"):
            raise Failure(f"the install runs {identity()}, not {target}")
        snaps = canary_snapshots()
        if len(snaps) != 1 or snaps[0]["id"] != green.get("snapshot"):
            raise Failure(f"tag canary on {[s['short_id'] for s in snaps]}, not only on {green.get('snapshot')}")
        return f"{green['summary']}; only snapshot {snaps[0]['short_id']} keeps the tag canary"

    checks.run(f"green night: {source} updated to {target}", green_checks)
    checks.run("green night: every unit active", lambda: up.healthy(units, 180))
    checks.run("green night: paseka doctor", lambda: up.doctor(120))

    def morning() -> str:
        done = up.as_account("systemctl", "--user", "start", "paseka-canary-report.service", timeout=300)
        journal = up.as_account("journalctl", "--user", "-u", "paseka-canary-report.service", "--no-pager",
                                "-o", "cat", "-n", "20").stdout
        if done.returncode != 0 or "published canary:" not in journal or not last_report().get("published"):
            raise Failure(f"exit {done.returncode}: {journal[-800:]}")
        again = up.as_account(f"{home}/.local/bin/paseka-canary", "report")
        if "reported already" not in again.stdout:
            raise Failure(f"a second report: {again.stdout} {again.stderr}")
        return [x for x in journal.splitlines() if x.startswith("published")][-1]

    checks.run("morning: the report published to the owner inbox once", morning)
    up.info(f"all {time.monotonic() - started:.0f} s")
    if checks.passed:
        annotate("notice", f"canary {source} -> {target} passed", "\n".join(checks.passed))
    return 1 if checks.failed else 0


def main(argv: list[str]) -> int:
    usage = "usage: canary_run.py FROM TARGET CACHE WORKDIR"
    if len(argv) != 4 or not all(re.fullmatch(r"v[0-9][0-9A-Za-z.-]*", a) for a in argv[:2]):
        print(usage, file=sys.stderr)
        return 2
    source, target = argv[:2]
    cache, work = (Path(a).resolve() for a in argv[2:])
    work.mkdir(parents=True, exist_ok=True)
    try:
        return run(cache, work, source, target)
    except (Failure, OSError) as e:
        annotate("error", f"canary {source} -> {target}", str(e))
        return 1
    finally:
        up.TAG = source


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
