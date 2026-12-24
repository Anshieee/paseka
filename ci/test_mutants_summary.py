"""Unit tests of ci/mutants_summary.py: `python3 -m unittest ci.test_mutants_summary`.

The outcomes.json here are synthetic but have the shape cargo-mutants writes: `name` of a mutant
already carries "file:line:col: ", exactly as its missed.txt lines do.
"""

import contextlib
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from ci.mutants_summary import main, outcomes, survivors

A = "crates/x/src/a.rs:10:5: replace f -> u8 with 0"
B = "crates/x/src/a.rs:20:9: replace + with * in g"
C = "crates/x/src/b.rs:3:7: replace == with != in h"
D = "crates/x/src/b.rs:8:1: replace k with ()"
E = "crates/x/src/c.rs:1:1: replace m -> bool with true"
F = "crates/x/src/c.rs:2:2: replace n with ()"


def outcome(name: str, summary: str) -> dict:
    file, line, col = (name.split(": ", 1)[0] + ":1").split(":")[:3]
    return {"scenario": {"Mutant": {"name": name, "package": "x", "file": file,
                                    "span": {"start": {"line": int(line), "column": int(col)},
                                             "end": {"line": int(line), "column": int(col) + 1}}}},
            "summary": summary}


def write_pass(root: Path, results: dict[str, str]) -> None:
    """A mutants.out of the second pass: outcomes.json (with the baseline) and missed.txt."""
    out = root / "again" / "mutants.out"
    out.mkdir(parents=True)
    doc = {"outcomes": [{"scenario": "Baseline", "summary": "Success"}]
           + [outcome(n, s) for n, s in results.items()]}
    (out / "outcomes.json").write_text(json.dumps(doc), encoding="utf-8")
    (out / "missed.txt").write_text("".join(f"{n}\n" for n, s in results.items() if s == "MissedMutant"),
                                    encoding="utf-8")


class Survivors(unittest.TestCase):
    def run_survivors(self, first: list[str], results: dict[str, str]) -> tuple[str, str]:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "missed.txt").write_text("".join(f"{n}\n" for n in first), encoding="utf-8")
            write_pass(root, results)
            self.assertEqual(survivors(root / "missed.txt", root / "again", root / "out"), 0)
            return ((root / "out" / "survivors.txt").read_text(encoding="utf-8"),
                    (root / "out" / "survivors.md").read_text(encoding="utf-8"))

    def test_outcome_name_is_the_name_of_missed_txt(self):
        with tempfile.TemporaryDirectory() as tmp:
            write_pass(Path(tmp), {A: "CaughtMutant"})
            self.assertEqual(outcomes(Path(tmp) / "again" / "mutants.out" / "outcomes.json"),
                             [(A, "CaughtMutant")])

    def test_caught_in_the_second_pass_is_not_untested(self):
        txt, md = self.run_survivors(
            [A, B, C, D, E],
            {A: "CaughtMutant", B: "MissedMutant", C: "CaughtMutant", D: "Timeout"})
        self.assertEqual(txt, f"{B}\n")
        self.assertIn("5 missed in the first pass, 1 still missed, 2 caught, 1 timed out or unviable, "
                      "1 not re-tested (time limit).", md)
        self.assertIn(f"## Not re-tested\n\n- `{E}`\n", md)
        for caught in (A, C, D):
            self.assertNotIn(f"`{caught}`", md)

    def test_all_caught_leaves_nothing_untested(self):
        txt, md = self.run_survivors([A, B], {A: "CaughtMutant", B: "CaughtMutant"})
        self.assertEqual(txt, "")
        self.assertIn("2 missed in the first pass, 0 still missed, 2 caught, 0 timed out or unviable, "
                      "0 not re-tested", md)
        self.assertNotIn("Not re-tested\n", md)

    def test_interrupted_second_pass_names_only_the_unreached(self):
        txt, md = self.run_survivors([A, B, E, F], {A: "CaughtMutant", B: "MissedMutant"})
        self.assertEqual(txt, f"{B}\n")
        self.assertIn("2 not re-tested (time limit)", md)
        self.assertIn(f"- `{E}`\n- `{F}`\n", md)


SOURCE = """\
fn f(a: u8, b: u8, c: u8) -> u8 {
    a | b | c
}

fn g(mut n: u8) -> u8 {
    first();
    n = n + 1;
    second();
    n = n + 1;
    n
}
"""
OR_1 = "crates/x/src/a.rs:2:7: replace | with ^ in f"
OR_2 = "crates/x/src/a.rs:2:11: replace | with ^ in f"
PLUS_1 = "crates/x/src/a.rs:7:11: replace + with - in g"
PLUS_2 = "crates/x/src/a.rs:9:11: replace + with - in g"


def entry(change: str, code: str, at: str | None, reason: str = "the bits are disjoint", file: str = "src/a.rs") -> str:
    """One entry in TOML; without `at` for None."""
    fields = {"file": file, "change": change, "code": code, "at": at, "reason": reason}
    return "[[equivalent]]\n" + "".join(f"{k} = {json.dumps(v)}\n" for k, v in fields.items() if v is not None)


def write_tree(root: Path, files: dict[str, str]) -> None:
    for name, text in files.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text, encoding="utf-8")


def run_main(argv: list[str], root: Path) -> tuple[int, str]:
    """(exit status, printed text)."""
    printed = io.StringIO()
    # An empty value keeps the synthetic summary off the page of the job that runs this test.
    with contextlib.redirect_stdout(printed), mock.patch.dict(os.environ, GITHUB_STEP_SUMMARY=""):
        status = main(argv, root)
    return status, printed.getvalue()


OR_1_ENTRY = entry("replace | with ^ in f", "a | b | c", "| b | c")
OR_2_ENTRY = entry("replace | with ^ in f", "a | b | c", "| c")


def merge_tree(root: Path, files: dict[str, str], results: dict[str, str]) -> tuple[int, str, str]:
    """(exit status, summary.md, printed line) of a merge of `results` over a tree of `files`."""
    write_tree(root, files)
    write_pass(root / "shards", results)
    status, printed = run_main(["merge", str(root / "shards"), str(root / "out")], root)
    summary = root / "out" / "summary.md"
    return status, summary.read_text(encoding="utf-8") if summary.exists() else "", printed


class Merge(unittest.TestCase):
    def merge(self, results: dict[str, str], listed: str | None, source: str = SOURCE) -> tuple[int, str, str]:
        """(exit status, summary.md, printed line) of a merge over crate `x` with the list `listed`."""
        with tempfile.TemporaryDirectory() as tmp:
            files = {"crates/x/src/a.rs": source}
            if listed is not None:
                files["crates/x/mutants-equivalent.toml"] = listed
            return merge_tree(Path(tmp), files, results)

    def test_explained_mutants_stand_apart_with_their_reason(self):
        status, md, printed = self.merge(
            {OR_1: "MissedMutant", PLUS_1: "MissedMutant", PLUS_2: "CaughtMutant"}, OR_1_ENTRY)
        self.assertEqual(status, 0)
        self.assertIn(f"## Missed, unexplained (1)\n\n- `{PLUS_1}`\n\n"
                      f"## Missed, explained (1)\n\n- `{OR_1}`: the bits are disjoint\n\n"
                      "## Stale entries of the lists (0)\n", md)
        self.assertIn("3 mutants, 2 missed (1 unexplained, 1 explained), 0 stale entries, 0 timed out", printed)

    def test_an_entry_follows_its_code_when_the_lines_move(self):
        moved = OR_1.replace(":2:7:", ":4:11:")
        source = "// one\n// two\n" + SOURCE.replace("    a | b", "        a | b")
        _, md, _ = self.merge({moved: "MissedMutant"}, OR_1_ENTRY, source)
        self.assertIn("## Missed, unexplained (0)\n", md)
        self.assertIn(f"- `{moved}`: the bits are disjoint\n", md)

    def test_the_same_change_twice_on_a_line_needs_two_entries(self):
        missed = {OR_1: "MissedMutant", OR_2: "MissedMutant"}
        _, md, _ = self.merge(missed, OR_2_ENTRY)
        self.assertIn(f"## Missed, unexplained (1)\n\n- `{OR_1}`\n", md)
        self.assertIn(f"## Missed, explained (1)\n\n- `{OR_2}`: ", md)
        _, md, _ = self.merge(missed, OR_1_ENTRY + OR_2_ENTRY)
        self.assertIn("## Missed, unexplained (0)\n", md)

    def test_code_that_occurs_twice_explains_nothing_until_the_lines_before_tell_it_apart(self):
        missed = {PLUS_1: "MissedMutant", PLUS_2: "MissedMutant"}
        change = "replace + with - in g"
        _, md, _ = self.merge(missed, entry(change, "n = n + 1;", "+ 1;"))
        self.assertIn("## Missed, unexplained (2)\n", md)
        self.assertIn(f"## Stale entries of the lists (1)\n\n- `crates/x/src/a.rs: {change}`: "
                      "its code occurs 2 times in the file, not once\n", md)
        _, md, _ = self.merge(missed, entry(change, "second();\nn = n + 1;", "+ 1;"))
        self.assertIn(f"## Missed, unexplained (1)\n\n- `{PLUS_1}`\n", md)
        self.assertIn(f"## Missed, explained (1)\n\n- `{PLUS_2}`: ", md)

    def test_an_entry_without_a_missed_mutant_is_stale(self):
        gone = entry("replace | with ^ in f", "a | d", "| d")
        status, md, printed = self.merge({OR_1: "CaughtMutant"}, OR_1_ENTRY + OR_2_ENTRY + gone)
        self.assertEqual(status, 0)
        self.assertIn(f"## Stale entries of the lists (3)\n\n- `{OR_1}`: CaughtMutant\n"
                      f"- `{OR_2}`: not among the tested mutants\n"
                      "- `crates/x/src/a.rs: replace | with ^ in f`: its code occurs 0 times", md)
        self.assertIn("3 stale entries", printed)

    def test_a_list_with_a_fault_is_an_error(self):
        for listed, fault in [
            (OR_1_ENTRY.replace("reason", "# reason"), "entry 1 has no reason"),
            (entry("replace | with ^ in f", "a | b | c", "| c", " "), "entry 1 has no reason"),
            (entry("replace | with ^ in f", "a | b | c", "| d"), "at is not the end"),
            (OR_1_ENTRY + 'line = "2"\n', "not a table of the keys"),
            (OR_1_ENTRY + OR_1_ENTRY, "two entries for"),
            ("[[equivalent]\n", "mutants-equivalent.toml: "),
            ("", "not a list of"),
        ]:
            with self.subTest(fault=fault):
                status, _, printed = self.merge({OR_1: "MissedMutant"}, listed)
                self.assertEqual(status, 1)
                self.assertIn("::error title=mutants::", printed)
                self.assertIn(fault, printed)

    def test_without_a_list_every_missed_mutant_stands_in_one_section(self):
        bare = "tools/run.py:4: replace a with b"
        status, md, printed = self.merge({OR_1: "MissedMutant", bare: "MissedMutant"}, None)
        self.assertEqual(status, 0)
        self.assertEqual(md, f"""# Mutation testing

Shards: 1, without results: 0 []

| Outcome | Mutants |
|---|---|
| MissedMutant | 2 |

| File | caught | missed | timeout | unviable |
|---|---|---|---|---|
| `crates/x/src/a.rs` | 0 | 1 | 0 | 0 |
| `tools/run.py` | 0 | 1 | 0 | 0 |

## Missed (2)

- `{OR_1}`
- `{bare}`

## Timed out (0)

""")
        self.assertEqual(printed, "::notice title=mutants::2 mutants, 2 missed, 0 timed out, "
                                  "0 shards without results\n")


HIVE_SOURCE = """\
def pick(a, b):
    return a or b


def last(a, b):
    a = None
    return a or b
"""
PICK = "hive.card.x_pick: return a or b -> return a and b"
LAST = "hive.card.x_last: return a or b -> return a and b"
PICK_ENTRY = entry(PICK, "def pick(a, b):\nreturn a or b", None, "both are flags", "hive/card.py")
OTHER_ENTRY = entry("hive.other.x_f: a = 1 -> a = None", "a = 1", None, "never read", "hive/other.py")


def hive_name(line: int, change: str, number: int, covered: bool = True) -> str:
    """The name ci/hive_mutants.py gives mutant `number` of a function in card.py."""
    function, text = change.split(": ", 1)
    return f"hive-py/hive/card.py:{line}: {'' if covered else 'no covering test: '}{function}__mutmut_{number}: {text}"


class HiveMerge(unittest.TestCase):
    def merge(self, results: dict[str, str], listed: str, source: str = HIVE_SOURCE) -> tuple[int, str, str]:
        with tempfile.TemporaryDirectory() as tmp:
            return merge_tree(Path(tmp), {"hive-py/hive/card.py": source, "hive-py/hive/other.py": "a = 1\n",
                                          "hive-py/mutants-equivalent.toml": listed}, results)

    def test_explained_unexplained_and_stale_stand_apart_and_in_the_notice(self):
        pick, last = hive_name(2, PICK, 1), hive_name(7, LAST, 2)
        gone = entry(PICK, "return a xor b", None, file="hive/card.py")
        status, md, printed = self.merge({pick: "MissedMutant", last: "MissedMutant"}, PICK_ENTRY + gone)
        self.assertEqual(status, 0)
        self.assertIn(f"## Missed, unexplained (1)\n\n- `{last}`\n\n"
                      f"## Missed, explained (1)\n\n- `{pick}`: both are flags\n\n"
                      "## Stale entries of the lists (1)\n\n"
                      f"- `hive-py/hive/card.py: {PICK}`: its code occurs 0 times in the file, not once\n", md)
        # The last step of hive-mutants.yml reads the notice's first count and its end.
        self.assertEqual(printed, "::notice title=mutants::2 mutants, 2 missed (1 unexplained, 1 explained), "
                                  "1 stale entries, 0 timed out, 0 shards without results\n")

    def test_an_entry_holds_for_another_line_number_and_coverage_of_its_mutant(self):
        moved = hive_name(4, PICK, 9, covered=False)
        _, md, _ = self.merge({moved: "MissedMutant"}, PICK_ENTRY, "# one\n# two\n" + HIVE_SOURCE)
        self.assertIn("## Missed, unexplained (0)\n", md)
        self.assertIn(f"- `{moved}`: both are flags\n", md)

    def test_an_entry_explains_no_other_change_or_function_with_its_code(self):
        others = [hive_name(2, "hive.card.x_pick: return a or b -> return None", 1), hive_name(7, LAST, 1)]
        _, md, _ = self.merge(dict.fromkeys(others, "MissedMutant"), PICK_ENTRY)
        self.assertIn("## Missed, unexplained (2)\n", md)
        self.assertIn(f"- `hive-py/hive/card.py:2: {PICK}`: not among the tested mutants\n", md)

    def test_a_caught_mutant_makes_its_entry_stale(self):
        _, md, _ = self.merge({hive_name(2, PICK, 1): "CaughtMutant"}, PICK_ENTRY)
        self.assertIn(f"## Stale entries of the lists (1)\n\n- `hive-py/hive/card.py:2: {PICK}`: CaughtMutant\n", md)

    def test_an_entry_of_a_module_outside_the_run_is_not_stale(self):
        _, md, printed = self.merge({hive_name(2, PICK, 1): "MissedMutant"}, PICK_ENTRY + OTHER_ENTRY)
        self.assertIn("## Stale entries of the lists (0)\n", md)
        self.assertIn("(0 unexplained, 1 explained), 0 stale entries", printed)

    def test_an_entry_of_a_function_outside_the_run_is_not_stale(self):
        gone = entry(PICK, "return a xor b", None, file="hive/card.py")
        last = entry(LAST, "a = None\nreturn a or b", None, file="hive/card.py")
        caught = {"01": hive_name(7, LAST, 2), "02": hive_name(6, "hive.card.x_last: a = None -> a = 1", 1)}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write_tree(root, {"hive-py/hive/card.py": HIVE_SOURCE,
                              "hive-py/mutants-equivalent.toml": PICK_ENTRY + gone + last})
            for shard, name in caught.items():
                doc = {"functions": {"hive-py/hive/card.py": ["hive.card.x_last"]},
                       "outcomes": [{"scenario": {"Mutant": {"name": name}}, "summary": "CaughtMutant"}]}
                write_tree(root, {f"shards/{shard}/outcomes.json": json.dumps(doc)})
            run_main(["merge", str(root / "shards"), str(root / "out")], root)
            md = (root / "out" / "summary.md").read_text(encoding="utf-8")
        self.assertIn(f"## Stale entries of the lists (1)\n\n- `hive-py/hive/card.py:7: {LAST}`: CaughtMutant\n", md)

    def test_each_suspicious_mutant_is_named(self):
        pick, last = hive_name(2, PICK, 1), hive_name(7, LAST, 2)
        _, md, _ = self.merge({last: "Suspicious", pick: "Suspicious"}, PICK_ENTRY)
        self.assertTrue(md.endswith(f"\n## Suspicious (2)\n\n- `{pick}`\n- `{last}`\n"), md)


class Lists(unittest.TestCase):
    def check(self, crate: str, hive: str = PICK_ENTRY) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as tmp:
            write_tree(Path(tmp), {"crates/x/src/a.rs": SOURCE, "crates/x/mutants-equivalent.toml": crate,
                                   "hive-py/hive/card.py": HIVE_SOURCE, "hive-py/mutants-equivalent.toml": hive})
            return run_main(["lists"], Path(tmp))

    def test_good_lists_of_the_crates_and_the_hive_pass(self):
        self.assertEqual(self.check(OR_1_ENTRY + OR_2_ENTRY),
                         (0, "2 lists of equivalent mutants, 3 entries, 0 faults\n"))

    def test_every_fault_is_named_with_its_list(self):
        no_reason = PICK_ENTRY.replace("reason", "# reason")
        twice = entry(PICK, "return a or b", None, file="hive/card.py")
        no_file = entry(PICK, "return a or b", None, file="hive/gone.py")
        with_at = entry(PICK, "def pick(a, b):\nreturn a or b", "a or b", file="hive/card.py")
        for hive, faults in [
            ("[[equivalent]\n", ["mutants-equivalent.toml: "]),
            (no_reason, ["entry 1 has no reason"]),
            (PICK_ENTRY + PICK_ENTRY, ["two entries for"]),
            (with_at, ["entry 1: a name of mutmut has no column"]),
            (twice + no_file, ["its code occurs 2 times in the file", "its code occurs 0 times in the file"]),
        ]:
            with self.subTest(faults=faults):
                status, printed = self.check(OR_1_ENTRY, hive)
                self.assertEqual(status, 1)
                errors = [l for l in printed.splitlines() if l.startswith("::error title=mutants::")]
                self.assertEqual(len(errors), len(faults), printed)
                for error, fault in zip(errors, faults):
                    self.assertIn("hive-py/mutants-equivalent.toml", error)
                    self.assertIn(fault, error)

    def test_a_fault_in_one_list_does_not_hide_that_of_another(self):
        status, printed = self.check(entry("replace | with ^ in f", "a | d", "| d"), "[[equivalent]\n")
        self.assertEqual(status, 1)
        self.assertIn("crates/x/mutants-equivalent.toml: ", printed)
        self.assertIn("hive-py/mutants-equivalent.toml: ", printed)
        self.assertIn("2 faults\n", printed)


if __name__ == "__main__":
    unittest.main()
