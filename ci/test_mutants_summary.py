"""Unit tests of ci/mutants_summary.py: `python3 -m unittest ci.test_mutants_summary`.

The outcomes.json here are synthetic but have the shape cargo-mutants writes: `name` of a mutant
already carries "file:line:col: ", exactly as its missed.txt lines do.
"""

import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path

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


def entry(change: str, code: str, at: str, reason: str = "the bits are disjoint") -> str:
    return "".join(["[[equivalent]]\n", 'file = "src/a.rs"\n', f"change = {json.dumps(change)}\n",
                    f"code = {json.dumps(code)}\n", f"at = {json.dumps(at)}\n",
                    f"reason = {json.dumps(reason)}\n"])


OR_1_ENTRY = entry("replace | with ^ in f", "a | b | c", "| b | c")
OR_2_ENTRY = entry("replace | with ^ in f", "a | b | c", "| c")


class Merge(unittest.TestCase):
    def merge(self, results: dict[str, str], listed: str | None, source: str = SOURCE) -> tuple[int, str, str]:
        """(exit status, summary.md, printed line) of a merge over crate `x` with the list `listed`."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "crates/x/src").mkdir(parents=True)
            (root / "crates/x/src/a.rs").write_text(source, encoding="utf-8")
            if listed is not None:
                (root / "crates/x/mutants-equivalent.toml").write_text(listed, encoding="utf-8")
            write_pass(root / "shards", results)
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                status = main(["merge", str(root / "shards"), str(root / "out")], root)
            summary = root / "out" / "summary.md"
            return status, summary.read_text(encoding="utf-8") if summary.exists() else "", printed.getvalue()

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


if __name__ == "__main__":
    unittest.main()
