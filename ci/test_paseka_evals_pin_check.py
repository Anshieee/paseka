"""Unit tests of ci/paseka_evals_pin_check.py: `python3 ci/test_paseka_evals_pin_check.py`."""

from __future__ import annotations

import contextlib
import io
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from paseka_evals_pin_check import main

PIN = "c" * 40
OTHER = "d" * 40
LINE = "example/evals snapshots-set-2000-01-01 " + "e" * 64
CALLS = f"""jobs:
  a:
    uses: pasekahq/paseka-evals/.github/workflows/evals-snapshot.yml@{PIN}
  b:
    uses: 'pasekahq/paseka-evals/.github/workflows/night-replay.yml@{PIN}' # pinned by ci/paseka-evals.pin
  c:
    steps:
      - uses: actions/checkout@{OTHER}
"""


def run(runner: str | None = PIN + "\n", snapshots: str | None = LINE + "\n",
        workflows: dict[str, str] | None = None, mode: list[str] | None = None,
        output: str | None = None) -> tuple[int, str]:
    """The check of a checkout with these pin files (None: absent) and workflows, with its output."""
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "ci").mkdir()
        flows = root / ".github" / "workflows"
        flows.mkdir(parents=True)
        for name, text in (("paseka-evals.pin", runner), ("paseka-evals-snapshots.pin", snapshots)):
            if text is not None:
                (root / "ci" / name).write_text(text, encoding="utf-8")
        for name, text in (workflows if workflows is not None else {"ci.yml": CALLS}).items():
            (flows / name).write_text(text, encoding="utf-8")
        out = io.StringIO()
        env = {k: v for k, v in os.environ.items() if k != "GITHUB_OUTPUT"}
        if output is not None:
            env["GITHUB_OUTPUT"] = output
        with contextlib.redirect_stdout(out), mock.patch.dict(os.environ, env, clear=True):
            status = main([*(mode or []), str(root)])
    return status, out.getvalue()


class PinCheck(unittest.TestCase):
    def test_calls_at_the_runner_pin_pass(self):
        status, out = run()
        self.assertEqual(status, 0, out)
        self.assertNotIn("::error", out)

    def test_a_call_at_another_sha_fails_naming_its_file_and_line(self):
        moved = CALLS.replace(f"night-replay.yml@{PIN}", f"night-replay.yml@{OTHER}")
        status, out = run(workflows={"ci.yml": CALLS, "assurance.yaml": moved})
        self.assertEqual(status, 1)
        self.assertEqual(out.count("::error title=paseka-evals pin::"), 1, out)
        self.assertIn(f".github/workflows/assurance.yaml:5: pasekahq/paseka-evals/.github/workflows/"
                      f"night-replay.yml@{OTHER} is not at ci/paseka-evals.pin ({PIN})", out)

    def test_a_call_by_branch_or_in_other_case_fails(self):
        for call in ("pasekahq/paseka-evals/.github/workflows/evals-snapshot.yml@main",
                     f"PasekaHQ/Paseka-Evals/.github/workflows/evals-snapshot.yml@{OTHER}",
                     "pasekahq/paseka-evals/.github/workflows/evals-snapshot.yml@"):
            with self.subTest(call=call):
                status, out = run(workflows={"ci.yml": f"jobs:\n  a:\n    uses: {call}\n"})
                self.assertEqual(status, 1)
                self.assertIn(".github/workflows/ci.yml:3: ", out)

    def test_a_one_word_ref_comment_on_a_call_fails(self):
        for comment in ("# main", "#v1.2.3", "# tag=v1   "):
            with self.subTest(comment=comment):
                call = f"pasekahq/paseka-evals/.github/workflows/evals-snapshot.yml@{PIN} {comment}"
                status, out = run(workflows={"ci.yml": f"jobs:\n  a:\n    uses: {call}\n"})
                self.assertEqual(status, 1)
                self.assertIn(".github/workflows/ci.yml:3: the comment `# ", out)

    def test_a_malformed_or_missing_runner_pin_fails(self):
        for text in (None, "", PIN[:7] + "\n", PIN + "\n" + PIN + "\n", PIN.upper() + "\n"):
            with self.subTest(text=text):
                status, out = run(runner=text)
                self.assertEqual(status, 1)
                self.assertIn("::error title=paseka-evals pin::ci/paseka-evals.pin: ", out)

    def test_a_malformed_or_missing_snapshot_pin_fails(self):
        for text in (None, "", "example/evals snapshots-set\n", f"evals snapshots-set {'e' * 64}\n",
                     f"example/evals snapshots-set {'e' * 63}\n", LINE + "\n" + LINE + "\n"):
            with self.subTest(text=text):
                status, out = run(snapshots=text)
                self.assertEqual(status, 1)
                self.assertIn("::error title=paseka-evals pin::ci/paseka-evals-snapshots.pin: ", out)

    def test_snapshot_line_prints_and_outputs_the_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = os.path.join(tmp, "output")
            status, out = run(runner=None, workflows={}, mode=["--snapshot-line"], output=output)
            self.assertEqual(status, 0, out)
            self.assertEqual(out, LINE + "\n")
            with open(output, encoding="utf-8") as f:
                self.assertEqual(f.read(), f"line={LINE}\n")

    def test_snapshot_line_of_a_malformed_or_missing_pin_fails(self):
        for text in (None, "", f"example/evals snapshots-set {'e' * 63}\n", LINE + "\n" + LINE + "\n",
                     f"example/evals snapshots-set {'e' * 64}\nline=x\n"):
            with self.subTest(text=text), tempfile.TemporaryDirectory() as tmp:
                output = os.path.join(tmp, "output")
                status, out = run(snapshots=text, mode=["--snapshot-line"], output=output)
                self.assertEqual(status, 1)
                self.assertIn("::error title=evals-snapshot::ci/paseka-evals-snapshots.pin: ", out)
                self.assertFalse(os.path.exists(output))

    def test_usage(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(main([]), 2)
            self.assertEqual(main(["--snapshot-line"]), 2)
            self.assertEqual(main(["--other", "."]), 2)
            self.assertEqual(main(["--snapshot-line", ".", "."]), 2)


if __name__ == "__main__":
    unittest.main()
