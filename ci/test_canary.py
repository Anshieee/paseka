"""Unit tests of deploy/canary/paseka-canary.py's choices and of how its run ends when a step
fails: `python3 -m unittest ci.test_canary`."""

import datetime
import hashlib
import hmac
import importlib.util
import json
import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

SCRIPT = Path(__file__).resolve().parent.parent / "deploy/canary/paseka-canary.py"
_spec = importlib.util.spec_from_file_location("paseka_canary", SCRIPT)
canary = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(canary)


class Choose(unittest.TestCase):
    LISTED = ["v0.1.1-nightly.20261211", "v0.1.0-rc.2", "v0.1.0-rc.1", "v0.1.0-nightly.20261210",
              "v0.1.0-alpha.12"]

    def test_nightly_takes_the_newest_listed_that_is_no_candidate(self):
        self.assertEqual(canary.choose(self.LISTED, "nightly"), "v0.1.1-nightly.20261211")
        self.assertEqual(canary.choose(self.LISTED[1:], "nightly"), "v0.1.0-nightly.20261210")
        self.assertEqual(canary.choose(["v0.1.0-alpha.12", "v0.1.0-alpha.11"], "nightly"), "v0.1.0-alpha.12")

    def test_candidate_takes_the_newest_open_candidate(self):
        self.assertEqual(canary.choose(self.LISTED, "candidate"), "v0.1.0-rc.2")
        self.assertIsNone(canary.choose(["v0.1.0", "v0.1.0-rc.2"], "candidate"))
        self.assertEqual(canary.choose(["v0.1.0-rc.9", "v0.1.0-rc.10"], "candidate"), "v0.1.0-rc.10")

    def test_nothing_listed(self):
        self.assertIsNone(canary.choose([], "nightly"))
        self.assertIsNone(canary.choose(["junk"], "candidate"))

    def test_newer_is_semver(self):
        self.assertTrue(canary.newer("v0.1.0-rc.1", "v0.1.0-nightly.20261210"))
        self.assertTrue(canary.newer("v0.1.1-nightly.20261213", "v0.1.0"))
        self.assertFalse(canary.newer("v0.1.0", "v0.1.1-nightly.20261212"))
        self.assertFalse(canary.newer("v0.1.0-alpha.12", "v0.1.0-alpha.12"))


class Mode(unittest.TestCase):
    def test_friday_and_saturday_take_the_candidate(self):
        days = ["fri", "sat"]
        # 2026-12-10 is a Thursday: its 04:00 run comes before the cut and takes the nightly.
        expected = {10: "nightly", 11: "candidate", 12: "candidate", 13: "nightly", 14: "nightly"}
        for day, mode in expected.items():
            self.assertEqual(canary.mode_of(datetime.datetime(2026, 12, day, 4, 0), days), mode, day)
        self.assertEqual(canary.mode_of(datetime.datetime(2026, 12, 11, 4, 0), []), "nightly")


class Report(unittest.TestCase):
    def test_the_mac_is_the_inbox_canonical_json(self):
        key = bytes(range(32))
        packet = {"version": 1, "kind": "task_result", "id": "canary:host:202612090400",
                  "payload": json.dumps({"text": "ok"}), "source_ts": 1765245600.0,
                  "trust": "untrusted-source-data"}
        canonical = ('{"id":"canary:host:202612090400","kind":"task_result","payload":"{\\"text\\": \\"ok\\"}",'
                     '"source_ts":1765245600.0,"trust":"untrusted-source-data","version":1}')
        self.assertEqual(canary.sign(key, packet), hmac.new(key, canonical.encode(), hashlib.sha256).hexdigest())

    def test_restic_time(self):
        self.assertAlmostEqual(canary.restic_time("2026-12-09T04:01:02.5+02:00"),
                               datetime.datetime(2026, 12, 9, 2, 1, 2, 500000, datetime.UTC).timestamp())
        with self.assertRaises(canary.CanaryError):
            canary.restic_time("yesterday")


class Config(unittest.TestCase):
    def test_absent_is_off_and_unknown_keys_are_refused(self):
        self.assertFalse(canary.load_config(Path("/nonexistent/canary.toml"))["enabled"])
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "canary.toml"
            path.write_text('[canary]\nenabled = true\nrepositry = "x"\n')
            with self.assertRaises(canary.CanaryError):
                canary.load_config(path)
            path.write_text('[canary]\nenabled = true\nbootstrap = "sudo"\n')
            with self.assertRaises(canary.CanaryError):
                canary.load_config(path)
            path.write_text('[canary]\nenabled = true\ncandidate_days = ["thu"]\n')
            self.assertEqual(canary.load_config(path)["candidate_days"], ["thu"])


class Bootstrap(unittest.TestCase):
    CONFIG = {"bootstrap": "account", "bootstrap_args": [], "bootstrap_url": "http://127.0.0.1/bootstrap.sh"}

    def test_an_install_over_its_limit_ends_with_everything_it_started(self):
        with tempfile.TemporaryDirectory() as d:
            script = f"sleep 300 & echo $! > {d}/child; echo $3 $4; wait\n".encode()
            with mock.patch.object(canary, "BOOTSTRAP_SECONDS", 1):
                done = canary.bootstrap(self.CONFIG, "v0.1.1", script)
                self.assertEqual(canary.exit_text(done), "exit 124, stopped after 1 s")
            self.assertEqual(done.stdout, "--tag v0.1.1\n")
            child = int((Path(d) / "child").read_text())
            deadline = time.monotonic() + 10
            while self.runs(child) and time.monotonic() < deadline:
                time.sleep(0.05)
            self.assertFalse(self.runs(child))

    @staticmethod
    def runs(pid: int) -> bool:
        try:
            stat = Path(f"/proc/{pid}/stat").read_text()
        except OSError:
            return False
        return stat.rsplit(")", 1)[1].split()[0] != "Z"

    def test_as_root_the_limit_runs_under_sudo(self):
        done = subprocess.CompletedProcess([], 0, "", "")
        with mock.patch.object(canary, "run", return_value=done) as run:
            canary.bootstrap({**self.CONFIG, "bootstrap": "root"}, "v0.1.1", b"")
        self.assertEqual(run.call_args.args[0][:9],
                         ["sudo", "-n", "timeout", "-k", "60", "3600", "sh", "-s", "--"])


class Doctor(unittest.TestCase):
    CONFIG = {"doctor": ["doctor"], "doctor_wait": 0}

    def test_a_doctor_that_does_not_end_is_red(self):
        with mock.patch.object(canary, "run", side_effect=canary.CanaryError("doctor: timed out")):
            self.assertEqual(canary.doctor(self.CONFIG), (False, ["FAIL doctor: timed out"]))

    def test_the_lines_that_are_not_ok(self):
        for code, out, expected in ((0, "ok a\n", (True, [])), (0, "ok a\nnote b\n", (True, ["note b"])),
                                    (1, "ok a\nFAIL b\n", (False, ["FAIL b"])), (1, "", (False, ["exit 1"]))):
            done = subprocess.CompletedProcess([], code, out, "")
            with mock.patch.object(canary, "run", return_value=done):
                self.assertEqual(canary.doctor(self.CONFIG), expected)


class Night(unittest.TestCase):
    """``command_run`` with the host's commands replaced and the real files of ``restore``."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.data = self.home / "data"
        self.data.mkdir()
        (self.data / "file").write_text("new release")
        (self.home / "db").write_text("new release")
        self.installs: list[str] = []
        self.install_codes = {"v0.2.0": 0, "v0.1.0": 0}
        self.doctors = [(False, ["FAIL synthetic"]), (True, [])]
        self.paths = [str(self.data), str(self.home / "db")]
        self.systemctl = mock.Mock(return_value=subprocess.CompletedProcess([], 0, "", ""))
        # A cut-short install left the engine stopped: active before the update, not after it.
        self.active = [["paseka-hive.timer", "paseka-engine.service"], ["paseka-hive.timer"]]
        self.config = {**canary.DEFAULTS, "enabled": True, "repository": "local"}
        backup = {"repositories": {"local": "repo"}, "keep_tags": ["canary"], "spool": self.home / "spool"}
        for name, value in {
            "HOME": self.home, "STATE": self.home / "canary", "systemctl": self.systemctl,
            "run": self.restic_restore, "bootstrap": self.bootstrap, "log": lambda text: None,
            "installed_tag": lambda: "v0.1.0", "github_releases": lambda config: ["v0.2.0"],
            "backup_config": lambda: backup, "fetch_bootstrap": lambda config: b"",
            "active_units": lambda: self.active.pop(0), "doctor": lambda config: self.doctors.pop(0),
            "take_snapshot": lambda *args: {"id": "0123456789", "paths": self.paths},
        }.items():
            patch = mock.patch.object(canary, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def bootstrap(self, config, tag, script):
        self.installs.append(tag)
        code = self.install_codes[tag]
        if isinstance(code, Exception):
            raise code
        return subprocess.CompletedProcess([], code, "", "")

    def restic_restore(self, command, timeout):
        """``paseka-backup restore``: the snapshot's paths under the target directory."""
        target = Path(command[3])
        for path in self.paths:
            restored = target / path.lstrip("/")
            restored.parent.mkdir(parents=True, exist_ok=True)
            if Path(path).is_dir():
                restored.mkdir()
                (restored / "file").write_text("snapshot")
            else:
                restored.write_text("snapshot")
        return subprocess.CompletedProcess(command, 0, "", "")

    def night(self) -> tuple[int, dict]:
        code = canary.command_run(self.config, "nightly", False)
        return code, json.loads((self.home / "canary/last.json").read_text())

    def started(self) -> list[str]:
        return [u for call in self.systemctl.call_args_list if call.args[0] == "start" for u in call.args[1:]]

    def texts(self) -> tuple[str, str]:
        return (self.data / "file").read_text(), (self.home / "db").read_text()

    def test_a_red_doctor_restores(self):
        code, report = self.night()
        self.assertEqual((code, report["outcome"]), (0, "restored"), report)
        self.assertEqual(self.installs, ["v0.2.0", "v0.1.0"])
        self.assertEqual(self.texts(), ("snapshot", "snapshot"))
        self.assertEqual(self.started(), ["paseka-engine.service", "paseka-hive.timer"])

    def test_an_install_that_fails_or_does_not_end_restores(self):
        for failure in (1, 124, canary.CanaryError("sudo: timed out")):
            with self.subTest(failure=failure):
                self.setUp()
                self.install_codes["v0.2.0"] = failure
                self.doctors = [(True, [])]
                code, report = self.night()
                self.assertEqual((code, report["outcome"]), (0, "restored"), report)
                self.assertIn("its install failed", report["summary"])
                self.assertEqual(self.installs, ["v0.2.0", "v0.1.0"])

    def test_a_move_that_fails_is_undone_and_the_units_start(self):
        rename = Path.rename

        def failing(source, to):
            if "paseka-canary-restore-" in str(source) and to == self.home / "db":
                raise OSError(18, "Invalid cross-device link")
            return rename(source, to)

        with mock.patch.object(Path, "rename", failing):
            code, report = self.night()
        self.assertEqual((code, report["outcome"]), (1, "restore-failed"), report)
        self.assertEqual(self.texts(), ("new release", "new release"))
        self.assertEqual(list(self.home.glob("*.before-restore-*")), [])
        self.assertEqual(self.installs, ["v0.2.0"])
        self.assertEqual(self.started(), ["paseka-engine.service", "paseka-hive.timer"])

    @unittest.skipIf(os.getuid() == 0, "root may replace every path")
    def test_a_path_of_root_stays_in_the_restored_directory(self):
        system = self.home / "etc"
        (system / "qb").mkdir(parents=True)
        (system / "qb/file").write_text("root's")
        self.paths.insert(0, str(system / "qb"))
        system.chmod(0o555)
        self.addCleanup(system.chmod, 0o755)
        code, report = self.night()
        self.assertEqual((code, report["outcome"]), (0, "restored"), report)
        self.assertEqual((system / "qb/file").read_text(), "root's")
        self.assertEqual(self.texts(), ("snapshot", "snapshot"))
        self.assertTrue([s for s in report["steps"] if s.startswith("left in ") and s.endswith(f": {system / 'qb'}")])

    def test_a_script_that_cannot_be_downloaded_changes_nothing(self):
        with mock.patch.object(canary, "fetch_bootstrap", side_effect=canary.CanaryError("cannot download")):
            code, report = self.night()
        self.assertEqual((code, report["outcome"], self.installs), (1, "failed", []))


if __name__ == "__main__":
    unittest.main()
