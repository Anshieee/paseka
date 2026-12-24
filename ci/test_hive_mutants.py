"""Unit tests of ci/hive_mutants.py: `python3 -m unittest ci.test_hive_mutants`.

The mutated tree is synthetic but has the files and names mutmut 3.10 writes.
"""

import contextlib
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from ci import hive_mutants
from ci.mutants_summary import merge

SOURCE = '''\
import os


def limit(value, top):
    """The value, at most top."""
    # Equal is allowed.
    if value > top:
        return top
    return value


class Card:
    @staticmethod
    def label(name):
        return "card " + name
'''

# What mutmut makes of SOURCE, without its trampolines.
MUTATED = '''\
import os


def x_limit__mutmut_orig(value, top):
    """The value, at most top."""
    # Equal is allowed.
    if value > top:
        return top
    return value


def x_limit__mutmut_1(value, top):
    """The value, at most top."""
    # Equal is allowed.
    if value >= top:
        return top
    return value


class Card:
    @staticmethod
    def xǁCardǁlabel__mutmut_orig(name):
        return "card " + name
    @staticmethod
    def xǁCardǁlabel__mutmut_1(name):
        return "card " - name
    @staticmethod
    def xǁCardǁlabel__mutmut_2(name):
        return "XXcard XX" + name
'''
SPANS = {
    "x_limit__mutmut_orig": [2, 9],
    "x_limit__mutmut_1": [10, 17],
    "xǁCardǁlabel__mutmut_orig": [21, 23],
    "xǁCardǁlabel__mutmut_1": [24, 26],
    "xǁCardǁlabel__mutmut_2": [27, 29],
}
LIMIT = "hive.card.x_limit__mutmut_1"
MINUS = "hive.card.xǁCardǁlabel__mutmut_1"
TEXT = "hive.card.xǁCardǁlabel__mutmut_2"
LIMIT_CHANGE = f"{LIMIT}: if value > top: -> if value >= top:"
MINUS_CHANGE = f"{MINUS}: return \"card \" + name -> return \"card \" - name"
KILLER = "tests/hive/test_card.py::test_limit"
UNSTABLE = "tests/hive/test_card.py::test_slow"


def failure(mutant: str, test: str, repeated: bool) -> dict:
    return {"mutant": mutant, "test": test, "repeated": repeated}


class Convert(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def results(self, codes: dict[str, int | None], failures: list[dict] | None = None,
                modules: str = "") -> tuple[dict[str, str], list[str], list[str]]:
        """Outcome by mutant name, missed.txt and timeout.txt of a run with these exit codes and failures; without
        `failures`, KILLER failed twice under each mutant whose exit code is a failure of pytest."""
        if failures is None:
            failures = [failure(m, KILLER, True) for m, code in codes.items() if code in (1, 3)]
        staged = self.root / "staged"
        mutated = staged / "mutants" / "hive"
        mutated.mkdir(parents=True)
        (staged / "hive").mkdir()
        (staged / "hive" / "card.py").write_text(SOURCE, encoding="utf-8")
        (mutated / "card.py").write_text(MUTATED, encoding="utf-8")
        (mutated / "card.py.meta").write_text(json.dumps({"exit_code_by_key": codes}), encoding="utf-8")
        (mutated / "card.py.spans").write_text(json.dumps({"version": 1, "spans": SPANS}), encoding="utf-8")
        (staged / "failures.jsonl").write_text("".join(json.dumps(f) + "\n" for f in failures), encoding="utf-8")
        out = self.root / "shards" / "hive-mutants-01"
        hive_mutants.convert(staged, out, modules)
        doc = json.loads((out / "outcomes.json").read_text(encoding="utf-8"))
        return ({o["scenario"]["Mutant"]["name"]: o["summary"] for o in doc["outcomes"]},
                (out / "missed.txt").read_text(encoding="utf-8").splitlines(),
                (out / "timeout.txt").read_text(encoding="utf-8").splitlines())

    def test_killed_survived_and_timed_out(self) -> None:
        outcomes, missed, timeouts = self.results({LIMIT: 1, MINUS: 0, TEXT: 36})
        text = f'hive-py/hive/card.py:15: {TEXT}: return "card " + name -> return "XXcard XX" + name'
        self.assertEqual(outcomes, {
            f"hive-py/hive/card.py:7: {LIMIT_CHANGE}": "CaughtMutant",
            f"hive-py/hive/card.py:15: {MINUS_CHANGE}": "MissedMutant",
            text: "Timeout",
        })
        self.assertEqual(missed, [f"hive-py/hive/card.py:15: {MINUS_CHANGE}"])
        self.assertEqual(timeouts, [text])

    def test_uncovered_is_missed_and_marked(self) -> None:
        outcomes, missed, _ = self.results({LIMIT: 33, MINUS: 1})
        name = f"hive-py/hive/card.py:7: no covering test: {LIMIT_CHANGE}"
        self.assertEqual(outcomes[name], "MissedMutant")
        self.assertEqual(missed, [name])

    def test_unchecked_and_unknown_codes_are_neither_caught_nor_missed(self) -> None:
        outcomes, missed, timeouts = self.results({LIMIT: None, MINUS: 99, TEXT: 3})
        self.assertEqual(sorted(outcomes.values()), ["CaughtMutant", "NotChecked", "Suspicious"])
        self.assertEqual((missed, timeouts), ([], []))

    def test_a_run_that_tested_nothing_fails(self) -> None:
        with self.assertRaises(SystemExit):
            self.results({LIMIT: None, MINUS: 33})

    def test_a_kill_without_a_repeated_failure_is_neither_caught_nor_missed(self) -> None:
        outcomes, missed, _ = self.results({LIMIT: 1, MINUS: 3, TEXT: 0}, [failure(LIMIT, UNSTABLE, False)])
        self.assertEqual(sorted(outcomes.values()), ["MissedMutant", "Suspicious", "Suspicious"])
        self.assertEqual(len(missed), 1)

    def test_tests_json_names_the_killer_and_each_failure_by_chance(self) -> None:
        _, missed, _ = self.results({LIMIT: 1, MINUS: 0}, [
            failure(LIMIT, UNSTABLE, False), failure(MINUS, UNSTABLE, False), failure(LIMIT, KILLER, True)])
        limit, minus = f"hive-py/hive/card.py:7: {LIMIT_CHANGE}", f"hive-py/hive/card.py:15: {MINUS_CHANGE}"
        self.assertEqual(missed, [minus])
        tests = json.loads((self.root / "shards" / "hive-mutants-01" / "tests.json").read_text(encoding="utf-8"))
        self.assertEqual(tests, {"killed": {limit: KILLER}, "chance": [
            {"test": UNSTABLE, "mutant": limit}, {"test": UNSTABLE, "mutant": minus}]})

    def test_chance_section_counts_failures_by_test_over_the_shards(self) -> None:
        for shard, tests in (("01", [KILLER, UNSTABLE]), ("02", [UNSTABLE])):
            path = self.root / "shards" / f"hive-mutants-{shard}" / "tests.json"
            path.parent.mkdir(parents=True)
            chance = [{"test": t, "mutant": LIMIT} for t in tests]
            path.write_text(json.dumps({"killed": {}, "chance": chance}), encoding="utf-8")
        section = hive_mutants.chance_section(self.root / "shards")
        self.assertIn("## Failed by chance (2)\n", section)
        self.assertTrue(section.endswith(f"\n- `{UNSTABLE}`: 2\n- `{KILLER}`: 1\n"), section)

    def summary_with_limit_listed(self) -> str:
        """The merged summary of the converted results when the hive's list has the mutant LIMIT."""
        hive = self.root / "hive-py"
        (hive / "hive").mkdir(parents=True)
        (hive / "hive" / "card.py").write_text(SOURCE, encoding="utf-8")
        change = LIMIT_CHANGE.replace("__mutmut_1", "")
        (hive / "mutants-equivalent.toml").write_text(
            f'[[equivalent]]\nfile = "hive/card.py"\nchange = "{change}"\ncode = "if value > top:"\n'
            'reason = "equal values are the same"\n', encoding="utf-8")
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.dict(os.environ, GITHUB_STEP_SUMMARY=""):
            merge(self.root / "shards", self.root / "out", self.root)
        return (self.root / "out" / "summary.md").read_text(encoding="utf-8")

    def test_an_entry_is_stale_only_in_a_run_that_takes_its_function(self) -> None:
        for modules, stale in (("card.py:label", 0), ("card.py:label card.py:limit", 1), ("card.py", 1),
                               ("card.py:label card.py", 1), ("", 1)):
            with self.subTest(modules=modules), tempfile.TemporaryDirectory() as tmp:
                self.root = Path(tmp)
                self.results({MINUS: 1}, modules=modules)
                self.assertIn(f"## Stale entries of the lists ({stale})\n", self.summary_with_limit_listed())

    def test_an_entry_of_the_hives_list_explains_the_converted_mutant(self) -> None:
        self.results({LIMIT: 33, MINUS: 1})
        summary = self.summary_with_limit_listed()
        self.assertIn("## Missed, unexplained (0)\n", summary)
        self.assertIn(f"- `hive-py/hive/card.py:7: no covering test: {LIMIT_CHANGE}`: equal values are the same\n", summary)

    def test_merged_summary_names_the_missed_mutant_and_the_lost_shard(self) -> None:
        self.results({LIMIT: 33, MINUS: 1})
        (self.root / "shards" / "hive-mutants-02").mkdir()
        # An empty value keeps the synthetic summary off the page of the job that runs this test.
        with contextlib.redirect_stdout(io.StringIO()), mock.patch.dict(os.environ, GITHUB_STEP_SUMMARY=""):
            merge(self.root / "shards", self.root / "out")
        summary = (self.root / "out" / "summary.md").read_text(encoding="utf-8")
        self.assertIn("without results: 1 ['hive-mutants-02']", summary)
        self.assertIn("| `hive-py/hive/card.py` | 1 | 1 | 0 | 0 |", summary)
        self.assertIn(f"- `hive-py/hive/card.py:7: no covering test: {LIMIT_CHANGE}`", summary)


class Change(unittest.TestCase):
    CALL = "total = add(" + ", ".join(f"value_{i}" for i in range(12)) + ")"

    def test_cut_changes_that_differ_past_the_cut_have_different_names(self) -> None:
        near = self.CALL.replace("add", "sub")
        far = near.replace("value_11", "None")
        names = [hive_mutants.change([self.CALL], [mutated])[1] for mutated in (near, far)]
        self.assertEqual(*(name.rpartition(" (")[0] for name in names))
        self.assertNotEqual(*names)

    def test_a_cut_change_keeps_its_name_at_another_indentation(self) -> None:
        mutated = self.CALL.replace("value_11", "None")
        self.assertEqual(hive_mutants.change([self.CALL], [mutated]),
                         hive_mutants.change(["    " + self.CALL], ["    " + mutated]))


class Shards(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.hive = self.root / "hive-py"
        for name in ("hive", "tests", "scripts", "texts"):
            (self.hive / name).mkdir(parents=True)
        (self.hive / "config.example.toml").write_text("", encoding="utf-8")
        (self.root / "contracts").mkdir()
        body = "".join(f"    total += value * {i}\n" for i in range(200))
        long = "".join(f"def step_{i}(value, total):\n{body}    return total\n\n\n" for i in range(6))
        (self.hive / "hive" / "card.py").write_text(SOURCE, encoding="utf-8")
        (self.hive / "hive" / "long.py").write_text(long, encoding="utf-8")

    def names(self, shard: list[hive_mutants.Function]) -> list[str]:
        return [f"{f.module}:{f.node.name}" for f in shard]

    def test_every_function_is_in_one_shard(self) -> None:
        plan = hive_mutants.shards(self.hive / "hive", "")
        self.assertGreater(len(plan), 1)
        self.assertEqual([n for shard in plan.values() for n in self.names(shard)],
                         ["card.py:limit", "card.py:label", *(f"long.py:step_{i}" for i in range(6))])

    def test_named_modules_only(self) -> None:
        plan = hive_mutants.shards(self.hive / "hive", "card.py")
        self.assertEqual([self.names(s) for s in plan.values()], [["card.py:limit", "card.py:label"]])

    def test_named_functions_only(self) -> None:
        plan = hive_mutants.shards(self.hive / "hive", "long.py:step_4 card.py:label, long.py:step_1")
        self.assertEqual([n for shard in plan.values() for n in self.names(shard)],
                         ["card.py:label", "long.py:step_1", "long.py:step_4"])

    def test_a_module_beside_its_function_is_taken_whole(self) -> None:
        for modules in ("card.py card.py:label", "card.py:label card.py"):
            with self.subTest(modules=modules):
                plan = hive_mutants.shards(self.hive / "hive", modules)
                self.assertEqual([self.names(s) for s in plan.values()], [["card.py:limit", "card.py:label"]])

    def test_a_function_mutmut_cannot_mutate_stops_the_plan_by_name(self) -> None:
        source = ("import functools\n\n\n@functools.cache\ndef cached():\n    return 1\n\n\n"
                  "def outer():\n    def inner():\n        return 1\n    return inner()\n\n\n"
                  "class Kind:\n    @property\n    def name(self):\n        return 'kind'\n")
        (self.hive / "hive" / "odd.py").write_text(source, encoding="utf-8")
        modules = "odd.py:outer odd.py:inner odd.py:cached odd.py:name odd.py:gone card.py:step_1 card.py:"
        with self.assertRaises(SystemExit) as stop:
            hive_mutants.shards(self.hive / "hive", modules)
        self.assertEqual(stop.exception.code, "no function that mutmut can mutate: "
                         "card.py:, card.py:step_1, odd.py:cached, odd.py:gone, odd.py:inner, odd.py:name")

    def test_unknown_module_is_an_error(self) -> None:
        for modules in ("card.py, gone.py", "card.py gone.py:limit"):
            with self.subTest(modules=modules), self.assertRaisesRegex(SystemExit, r"no such module in .*: gone\.py$"):
                hive_mutants.shards(self.hive / "hive", modules)

    def test_stage_excludes_the_functions_of_other_shards(self) -> None:
        shard = [f for f in hive_mutants.functions(self.hive / "hive", "card.py") if f.node.name == "label"]
        staged = self.root / "staged"
        hive_mutants.stage(self.hive, self.root / "contracts", staged, shard)
        self.assertEqual(
            (staged / "hive" / "card.py").read_text(encoding="utf-8"),
            SOURCE.replace("def limit(value, top):", "def limit(value, top):  # pragma: no mutate block"))

    def test_stage_marks_the_end_of_a_long_signature(self) -> None:
        source = ("def wide(\n    a,  # first\n    b,\n) -> int:  # sum\n\n    # Why.\n"
                  "    @cached\n    def inner():\n        return a\n    return inner() + b\n\n\ndef last():\n    return 1\n")
        (self.hive / "hive" / "wide.py").write_text(source, encoding="utf-8")
        shard = [f for f in hive_mutants.functions(self.hive / "hive", "wide.py") if f.node.name == "last"]
        staged = self.root / "staged"
        hive_mutants.stage(self.hive, self.root / "contracts", staged, shard)
        self.assertEqual((staged / "hive" / "wide.py").read_text(encoding="utf-8"),
                         source.replace("# sum", "# sum  # pragma: no mutate block"))


if __name__ == "__main__":
    unittest.main()
