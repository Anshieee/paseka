"""pytest plugin of the hive's mutation runs (ADR-0197): under a mutant a failed test runs again in the same process,
and only a second failure is reported. Without a mutant it changes nothing.

`ci/hive_mutants.py stage` puts it into the tree mutmut runs. Each failure appends the line
``{"mutant": ..., "test": ..., "repeated": ...}`` to ``failures.jsonl`` beside the directory pytest runs in.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

import pytest
from _pytest.runner import runtestprotocol


def failed(reports: list[pytest.TestReport]) -> bool:
    return any(report.failed for report in reports)


class Repeat:
    def __init__(self, mutant: str, failures: Path) -> None:
        self.mutant, self.failures = mutant, failures

    def pytest_runtest_protocol(self, item: pytest.Item, nextitem: pytest.Item | None) -> bool:
        item.ihook.pytest_runtest_logstart(nodeid=item.nodeid, location=item.location)
        # Unlogged, since `-x` ends the session at the first failed report it sees.
        reports = runtestprotocol(item, log=False, nextitem=nextitem)
        if failed(reports):
            reports = runtestprotocol(item, log=False, nextitem=nextitem)
            self.record(item.nodeid, failed(reports))
        for report in reports:
            item.ihook.pytest_runtest_logreport(report=report)
        item.ihook.pytest_runtest_logfinish(nodeid=item.nodeid, location=item.location)
        return True

    def record(self, test: str, repeated: bool) -> None:
        line = json.dumps({"mutant": self.mutant, "test": test, "repeated": repeated})
        with self.failures.open("a", encoding="utf-8") as f:
            f.write(line + "\n")


def pytest_configure(config: pytest.Config) -> None:
    # Outside a mutant mutmut sets the name of its stage, such as `stats`, or an empty one.
    mutant = os.environ.get("MUTANT_UNDER_TEST", "")
    if "__mutmut_" in mutant:
        config.pluginmanager.register(Repeat(mutant, Path.cwd().parent / "failures.jsonl"))
