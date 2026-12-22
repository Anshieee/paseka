"""Unit tests of ci/matrix_if_lint.py: `python3 -m unittest ci.test_matrix_if_lint`."""

import contextlib
import io
import tempfile
import unittest
from pathlib import Path

from ci.matrix_if_lint import main

HEAD = """name: CI
on:
  pull_request:
jobs:
  changes:
    runs-on: ubuntu-24.04
    if: ${{ github.event_name == 'pull_request' }}
    steps:
      - run: true
"""

SKIPPABLE = HEAD + """  shards:
    needs: changes
    if: ${{ !cancelled() && needs.changes.outputs.docs_only != 'true' }}
    runs-on: ubuntu-24.04
    strategy:
      fail-fast: false
      matrix:
        shard: [a, b]
    steps:
      - if: ${{ !cancelled() && matrix.shard == 'a' }}
        run: true
"""

STEPS_SKIP = HEAD + """  shards:
    needs: changes
    if: ${{ !cancelled() }}
    runs-on: ubuntu-24.04
    env:
      FULL_RUN: ${{ needs.changes.outputs.docs_only != 'true' }}
    strategy:
      matrix:
        shard: [a, b]
    steps:
      - if: ${{ env.FULL_RUN == 'true' && matrix.shard == 'a' }}
        run: true
"""


FLOW_STRATEGY = HEAD + """  shards:
    if: ${{ github.event_name == 'pull_request' }}
    runs-on: ubuntu-24.04
    strategy: {matrix: {shard: [a, b]}}
    steps:
      - run: true
"""

REINDENTED = """name: CI
jobs: # every job below is indented by four, its keys by eight
    shards:
        if: ${{ github.event_name == 'pull_request' }}
        runs-on: ubuntu-24.04
        strategy:
            matrix:
                shard: [a, b]
        steps:
            - run: true
"""


class Lint(unittest.TestCase):
    def run_lint(self, *texts: str) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as tmp:
            paths = []
            for index, text in enumerate(texts):
                path = Path(tmp) / f"w{index}.yml"
                path.write_text(text, encoding="utf-8")
                paths.append(str(path))
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                status = main(paths)
        return status, out.getvalue()

    def test_a_matrix_job_its_if_can_skip_is_refused(self):
        status, out = self.run_lint(SKIPPABLE)
        self.assertEqual(status, 1)
        self.assertIn("::error title=matrix job if::", out)
        self.assertIn("w0.yml:10: matrix job `shards`", out)

    def test_a_matrix_job_on_not_cancelled_that_skips_its_steps_passes(self):
        self.assertEqual(self.run_lint(STEPS_SKIP)[0], 0)

    def test_a_matrix_job_without_if_or_on_always_passes(self):
        without = STEPS_SKIP.replace("    if: ${{ !cancelled() }}\n", "")
        always = STEPS_SKIP.replace("${{ !cancelled() }}", "always()")
        self.assertEqual(self.run_lint(without, always)[0], 0)

    def test_a_job_without_matrix_may_skip(self):
        self.assertEqual(self.run_lint(HEAD)[0], 0)

    def test_a_folded_if_is_read_whole(self):
        folded = SKIPPABLE.replace(
            "    if: ${{ !cancelled() && needs.changes.outputs.docs_only != 'true' }}\n",
            "    if: >-\n      ${{ !cancelled()\n      && needs.changes.outputs.docs_only != 'true' }}\n",
        )
        self.assertEqual(self.run_lint(folded)[0], 1)
        quoted = STEPS_SKIP.replace("${{ !cancelled() }}", "'${{ !cancelled() }}' # every run")
        self.assertEqual(self.run_lint(quoted)[0], 0)

    def test_every_file_is_checked(self):
        status, out = self.run_lint(STEPS_SKIP, SKIPPABLE)
        self.assertEqual(status, 1)
        self.assertIn("w1.yml:10:", out)
        self.assertNotIn("w0.yml", out)

    def test_a_flow_style_strategy_is_checked(self):
        status, out = self.run_lint(FLOW_STRATEGY)
        self.assertEqual(status, 1)
        self.assertIn("matrix job `shards`", out)
        allowed = FLOW_STRATEGY.replace(
            "github.event_name == 'pull_request'", "!cancelled()"
        )
        self.assertEqual(self.run_lint(allowed)[0], 0)
        no_matrix = FLOW_STRATEGY.replace("{matrix: {shard: [a, b]}}", "{fail-fast: false}")
        self.assertEqual(self.run_lint(no_matrix)[0], 0)

    def test_a_reindented_matrix_job_is_checked(self):
        status, out = self.run_lint(REINDENTED)
        self.assertEqual(status, 1)
        self.assertIn("w0.yml:3: matrix job `shards`", out)
        allowed = REINDENTED.replace(
            "github.event_name == 'pull_request'", "!cancelled()"
        )
        self.assertEqual(self.run_lint(allowed)[0], 0)

    def test_a_job_that_cannot_be_parsed_is_refused_by_name(self):
        inline = HEAD + "  shards: {strategy: {matrix: {shard: [a]}}, if: failure()}\n"
        alias = FLOW_STRATEGY.replace("{matrix: {shard: [a, b]}}", "*shared-strategy")
        for text in (inline, alias):
            status, out = self.run_lint(text)
            self.assertEqual(status, 1)
            self.assertIn("cannot check job `shards`", out)

    def test_no_workflow_is_a_usage_error(self):
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(main([]), 2)


if __name__ == "__main__":
    unittest.main()
