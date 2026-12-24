"""Unit tests of ci/ci_selection.py: `python3 -m unittest ci.test_ci_selection`."""

import contextlib
import io
import os
import subprocess
import tempfile
import unittest
from unittest import mock

from ci.ci_selection import SelectionError, changed_paths, documentation, git, main, select

BASE = "a" * 40


def diff(*entries: str) -> bytes:
    return b"".join(e.encode() + b"\0" for e in entries)


def pr(*entries: str, base: str = BASE) -> dict:
    return select("pull_request", base, lambda *args: diff(*entries))


class Selection(unittest.TestCase):
    def test_docs_only(self):
        plan = pr("M", "docs/dev/roadmap.md", "A", "docs/dev/architecture/adr/0200-x.md")
        self.assertTrue(plan["docs_only"], plan)

    def test_root_and_crate_docs_and_license(self):
        plan = pr("M", "README.md", "M", "AGENTS.md", "M", "crates/core/AGENTS.md",
                  "M", "crates/garden/README.md", "M", "deploy/ansible/README.md", "M", "LICENSE")
        self.assertTrue(plan["docs_only"], plan)

    def test_docs_with_ci_script(self):
        self.assertFalse(pr("M", "docs/dev/roadmap.md", "M", "ci/x.py")["docs_only"])

    def test_rename_of_code_into_docs_counts_both_paths(self):
        self.assertFalse(pr("R100", "ci/x.md", "docs/x.md")["docs_only"])
        self.assertTrue(pr("R090", "docs/a.md", "docs/b.md")["docs_only"])

    def test_paths_outside_the_allowlist(self):
        for path in ("crates/channels/tests/fixtures/render/x.md", "contracts/CHANGELOG.md",
                     "Cargo.lock", "Cargo.toml", "docs/example.toml", ".github/x.md",
                     "deploy/SOUL.md.in", "deploy/ansible/hardening.yml",
                     "crates/core/src/x.md", "hive-py/AGENTS.md", "ecosystem.lock",
                     "contracts/c4g-qb-gateway.openapi.json"):
            with self.subTest(path=path):
                self.assertFalse(documentation(path))
                self.assertFalse(pr("M", path)["docs_only"])

    def test_empty_diff(self):
        self.assertFalse(pr()["docs_only"])

    def test_unsafe_paths(self):
        for path in ("../README.md", "docs/../x.md", "/README.md"):
            with self.subTest(path=path):
                self.assertFalse(pr("M", path)["docs_only"])

    def test_git_error(self):
        def fail(*args):
            raise SelectionError("git diff failed")

        self.assertFalse(select("pull_request", BASE, fail)["docs_only"])

    def test_missing_or_inexact_base(self):
        self.assertFalse(pr("M", "README.md", base="")["docs_only"])
        self.assertFalse(pr("M", "README.md", base="main")["docs_only"])

    def test_non_pull_request_events(self):
        docs = lambda *args: diff("M", "README.md")  # noqa: E731
        for event in ("push", "workflow_dispatch", ""):
            with self.subTest(event=event):
                self.assertFalse(select(event, BASE, docs)["docs_only"])

    def test_malformed_diff(self):
        for data in (b"M\0README.md", b"X\0README.md\0", b"R100\0README.md\0", b"M\0\xff.md\0"):
            with self.subTest(data=data), self.assertRaises(SelectionError):
                changed_paths(data)
            self.assertFalse(select("pull_request", BASE, lambda *a, d=data: d)["docs_only"])

    def test_evals_run_for_the_garden_the_memory_and_the_evals_pins(self):
        for path in ("crates/garden/src/edge.rs", "crates/memory/Cargo.toml",
                     "crates/memory/x.md", "ci/paseka-evals.pin",
                     "ci/paseka-evals-snapshots.pin"):
            with self.subTest(path=path):
                self.assertTrue(pr("M", "docs/dev/roadmap.md", "M", path)["evals"])

    def test_docs_only_in_the_garden_and_the_memory_skips_evals(self):
        for paths in (("crates/garden/README.md",), ("crates/memory/AGENTS.md",),
                      ("crates/garden/README.md", "crates/memory/README.md", "docs/dev/x.md")):
            with self.subTest(paths=paths):
                plan = pr(*(e for p in paths for e in ("M", p)))
                self.assertTrue(plan["docs_only"], plan)
                self.assertFalse(plan["evals"], plan)
                self.assertFalse(select("push", BASE, lambda *a, p=paths: diff(
                    *(e for x in p for e in ("M", x))))["evals"])
        # A path beside the docs still runs them, and so does a `.md` off the docs allowlist.
        for path in ("crates/garden/src/edge.rs", "crates/memory/x.md", "crates/memory/src/x.md"):
            with self.subTest(path=path):
                plan = pr("M", "crates/garden/README.md", "M", path)
                self.assertFalse(plan["docs_only"], plan)
                self.assertTrue(plan["evals"], plan)

    def test_evals_skip_other_paths(self):
        for path in ("crates/garden-embed/src/main.rs", "crates/engine/src/lib.rs",
                     "ci/paseka-evals.py", "docs/dev/roadmap.md", "crates/gardenx/a.rs"):
            with self.subTest(path=path):
                self.assertFalse(pr("M", path)["evals"])

    def test_evals_follow_both_paths_of_a_rename(self):
        self.assertTrue(pr("R100", "crates/memory/src/a.rs", "crates/engine/src/a.rs")["evals"])

    def test_a_push_selects_evals_by_its_diff(self):
        garden = lambda *args: diff("M", "crates/garden/src/edge.rs")  # noqa: E731
        engine = lambda *args: diff("M", "crates/engine/src/lib.rs")  # noqa: E731
        self.assertTrue(select("push", BASE, garden)["evals"])
        self.assertFalse(select("push", BASE, engine)["evals"])
        self.assertFalse(select("push", BASE, garden)["docs_only"])

    def test_evals_run_on_any_doubt(self):
        def fail(*args):
            raise SelectionError("git diff failed")

        self.assertTrue(pr()["evals"])
        self.assertTrue(select("pull_request", BASE, fail)["evals"])
        self.assertTrue(select("push", "0" * 40, fail)["evals"])
        self.assertTrue(pr("M", "README.md", base="")["evals"])
        self.assertTrue(select("pull_request", BASE, lambda *a: b"X\0x\0")["evals"])
        for event in ("workflow_dispatch", ""):
            with self.subTest(event=event):
                self.assertTrue(select(event, BASE, lambda *a: diff("M", "README.md"))["evals"])

    def test_main_writes_both_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, shown_summary = os.path.join(tmp, "output"), os.path.join(tmp, "summary")
            env = {"GITHUB_EVENT_NAME": "workflow_dispatch", "BASE_SHA": "", "GITHUB_OUTPUT": out,
                   "GITHUB_STEP_SUMMARY": shown_summary}
            with mock.patch.dict(os.environ, env), \
                    contextlib.redirect_stdout(io.StringIO()) as shown:
                self.assertEqual(main(["ci_selection.py", os.path.join(tmp, "plan.json")]), 0)
            with open(out, encoding="utf-8") as f:
                self.assertEqual(f.read(), "docs_only=false\nevals=true\n")
            self.assertIn("docs_only=false evals=true: ", shown.getvalue())
            with open(shown_summary, encoding="utf-8") as f:
                self.assertIn("- Snapshot evals: run\n", f.read())

    def test_real_git_diff(self):
        with tempfile.TemporaryDirectory() as repo:
            def run(*args):
                env = {**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@example.invalid",
                       "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@example.invalid"}
                return subprocess.run(["git", "-C", repo, *args], env=env, check=True,
                                      capture_output=True).stdout

            def commit(path):
                os.makedirs(os.path.join(repo, os.path.dirname(path)), exist_ok=True)
                with open(os.path.join(repo, path), "a", encoding="utf-8") as f:
                    f.write("x\n")
                run("add", "-A")
                run("commit", "-q", "-m", path)
                return run("rev-parse", "HEAD").decode().strip()

            run("init", "-q")
            base = commit("README.md")
            commit("docs/a b.md")
            in_repo = lambda *args: git(*args, cwd=repo)  # noqa: E731
            plan = select("pull_request", base, in_repo)
            self.assertTrue(plan["docs_only"], plan)
            self.assertEqual(plan["paths"], ["docs/a b.md"])
            self.assertFalse(plan["evals"], plan)
            commit("Cargo.toml")
            self.assertFalse(select("pull_request", base, in_repo)["docs_only"])
            commit("crates/memory/src/lib.rs")
            self.assertTrue(select("push", base, in_repo)["evals"])
            # An unknown base is a git error, so a full run.
            self.assertFalse(select("pull_request", "b" * 40, in_repo)["docs_only"])


if __name__ == "__main__":
    unittest.main()
