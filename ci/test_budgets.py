"""Unit tests of the helpers of ci/budgets.sh: `python3 -m unittest ci.test_budgets`.

The static check once passed whenever file(1) did not print "dynamically linked", so a failing
file(1) or a missing binary passed it silently; `measured` gave an empty value for a key the
driver did not report, which `[ "" -gt N ]` let pass. Each such case here must fail."""

import pathlib
import re
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("budgets.sh").read_text()
HELPER = re.search(r"^static_or_fail\(\) \{\n.*?^\}\n", SCRIPT, re.S | re.M).group(0)
MEASURED = re.search(r"^measured\(\) \{\n.*?^\}\n", SCRIPT, re.S | re.M).group(0)


def check(path: str) -> tuple[str, str]:
    """The `fail` flag and the output of `static_or_fail <path> probe`."""
    out = subprocess.run(
        ["bash", "-c", HELPER + 'fail=0; static_or_fail "$1" probe; echo "fail=$fail"', "bash", path],
        capture_output=True, text=True, check=True,
    ).stdout
    return out.splitlines()[-1], out


class StaticOrFail(unittest.TestCase):
    def test_a_dynamic_executable_fails(self):
        flag, out = check("/bin/sh")
        self.assertEqual(flag, "fail=1", out)

    def test_a_missing_binary_fails(self):
        flag, out = check("/nonexistent/paseka")
        self.assertEqual(flag, "fail=1", out)
        self.assertIn("not a static executable", out)

    def test_a_file_that_is_no_executable_fails(self):
        with tempfile.NamedTemporaryFile("w", suffix=".txt") as f:
            f.write("text\n")
            f.flush()
            flag, out = check(f.name)
        self.assertEqual(flag, "fail=1", out)

    def test_every_static_check_goes_through_the_helper(self):
        silent = [line for line in SCRIPT.splitlines()
                  if "grep -q 'dynamically linked'" in line and "if !" not in line]
        self.assertEqual(silent, [])


class Measured(unittest.TestCase):
    def run_measured(self, key: str) -> tuple[str, str]:
        with tempfile.TemporaryDirectory() as work:
            value = subprocess.run(
                ["bash", "-c", MEASURED + 'run=$(printf "rss_kb 812\\nready_us 40\\n"); measured "$1"',
                 "bash", key], capture_output=True, text=True, check=True, env={"work": work},
            ).stdout.strip()
            missing = pathlib.Path(work, "missing")
            return value, missing.read_text() if missing.exists() else ""

    def test_a_reported_key_gives_its_value(self):
        self.assertEqual(self.run_measured("ready_us"), ("40", ""))

    def test_a_missing_key_is_noted_for_the_run_to_fail(self):
        self.assertEqual(self.run_measured("p99_us"), ("", "p99_us\n"))

    def test_the_run_fails_on_a_noted_key(self):
        self.assertIn('if [ -s "$work/missing" ]', SCRIPT)


if __name__ == "__main__":
    unittest.main()
