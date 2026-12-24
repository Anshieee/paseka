"""Summary of the sharded mutation runs of the workflows `engine-mutants` (cargo-mutants), `assurance`
(cargo-mutants, ADR-0087 E12a) and `hive-mutants` (mutmut, ADR-0197).

``python3 ci/mutants_summary.py merge DIR OUT`` reads every ``DIR/*/outcomes.json`` (one
``mutants.out`` per shard, as cargo-mutants writes it), writes ``OUT/missed.txt`` (the names of
the mutants no test caught, one per line, sorted), ``OUT/missed.re`` (one anchored, escaped regex
per name, for ``cargo mutants -F``) and ``OUT/summary.md`` (counts per outcome and per file, the
missed, timed-out and Suspicious mutants), prints the summary into ``$GITHUB_STEP_SUMMARY`` when set
and one ``::notice`` line. A shard whose ``outcomes.json`` is missing (cut by the job's time limit) is
named in the summary as not tested: a coverage gap, never a pass.

A crate may list its equivalent mutants in ``mutants-equivalent.toml`` beside its ``src/``, the hive in
``hive-py/mutants-equivalent.toml``; ``merge`` then shows the missed mutants without an entry first and
apart from the explained ones, and names each entry that matches no missed mutant as stale. A survivor
or a stale entry never changes the exit status; a list that cannot be read or an entry without a reason
is exit 1. One entry per mutant:

    [[equivalent]]
    file = "src/a.rs"                  # relative to the crate
    change = "replace | with ^ in f"   # the mutant's name after its location
    code = "let n = a | b | c;"        # its source line; indentation is ignored
    at = "| c;"                        # that line from the mutated place on; left out: all of it
    reason = "Why no observable behaviour differs."

``code`` must occur once in the file: put the lines before the mutant's own into it until it does.

An entry of the hive has ``file = "hive/a.py"`` and no ``at``, since a name of mutmut has no column. Its
``change`` is the name after the line, without ``no covering test: `` and without mutmut's number:

    change = "hive.a.x_f: return a or b -> return a and b"

A name whose texts are cut ends with a digest of the whole change, so no two mutants of a line share one.
An entry of a module that the run did not mutate is not stale, nor is one of a function that the run left out:
``functions`` in the ``outcomes.json`` of a run over some functions of a file maps the file to their names.

``python3 ci/mutants_summary.py lists`` reads every checked-in list and fails when one cannot be read,
names a mutant twice, or has an entry without a reason or whose ``code`` is not once in its file.

``python3 ci/mutants_summary.py survivors MISSED OUTCOMES_DIR OUT`` compares the second pass
(the strong tests) with the first: the mutants still missed are the survivors to triage by hand,
written to ``OUT/survivors.txt`` and the summary. A mutant of the first pass whose second-pass outcome
is CaughtMutant is counted as caught; one with any other outcome (timeout, unviable) is counted
apart; only a mutant without any second-pass outcome is "not re-tested".
"""

from __future__ import annotations

import json
import os
import re
import sys
import tomllib
from collections import Counter, defaultdict
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parent.parent
LIST_NAME = "mutants-equivalent.toml"
LIST_KEYS = {"file", "change", "code", "at", "reason"}
HIVE = "hive-py"
# What a name of mutmut has before its change: `file:line: [no covering test: ]module.function__mutmut_7: `.
MUTMUT_NAME = re.compile(r"([^:]+:\d+: )(?:no covering test: )?([\w.]+)__mutmut_\d+: ")


class ListError(Exception):
    pass


class Listed(NamedTuple):
    """An entry of a list: the name of its mutant, or the `fault` that hides where in `file` the mutant is."""

    file: str
    name: str
    reason: str
    fault: str


def outcomes(path: Path) -> list[tuple[str, str]]:
    """(mutant name, summary) of every mutant in one outcomes.json; the baseline is skipped."""
    doc = json.loads(path.read_text(encoding="utf-8"))
    out = []
    for o in doc.get("outcomes", []):
        scenario = o.get("scenario")
        if not isinstance(scenario, dict) or "Mutant" not in scenario:
            continue
        m = scenario["Mutant"]
        # cargo-mutants' `name` already is "file:line:col: replace X with Y in f": the same text as
        # its missed.txt, so it is used as is. Prefixing the location again made no name of the
        # second pass match the first one, and every caught mutant was reported as not re-tested.
        name = m.get("name")
        if not name:
            start = m.get("span", {}).get("start", {})
            name = f"{m.get('file')}:{start.get('line')}:{start.get('column')}: {m.get('description', '')}"
        out.append((name, o.get("summary", "Unknown")))
    return out


def names_from_txt(path: Path) -> list[str]:
    return [l.strip() for l in path.read_text(encoding="utf-8").splitlines() if l.strip()] if path.exists() else []


def read_list(path: Path) -> list[dict[str, str]]:
    """The checked entries of one list of equivalent mutants, ``at`` filled in."""
    try:
        doc = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, tomllib.TOMLDecodeError) as e:
        raise ListError(f"{path}: {e}") from e
    entries = doc.get("equivalent")
    if set(doc) != {"equivalent"} or not isinstance(entries, list):
        raise ListError(f"{path}: not a list of [[equivalent]] tables")
    checked = []
    for number, entry in enumerate(entries, 1):
        where = f"{path}: entry {number}"
        if not isinstance(entry, dict) or not set(entry) <= LIST_KEYS:
            raise ListError(f"{where}: not a table of the keys {', '.join(sorted(LIST_KEYS))}")
        for key in sorted(LIST_KEYS - {"at"} | set(entry)):
            if not isinstance(entry.get(key), str) or not entry[key].strip():
                raise ListError(f"{where} has no {key}")
        if "at" in entry and entry["file"].endswith(".py"):
            raise ListError(f"{where}: a name of mutmut has no column, so its entry has no at")
        line = entry["code"].strip().splitlines()[-1].strip()
        at = entry.get("at", line).strip()
        if not line.endswith(at):
            raise ListError(f"{where}: at is not the end of the last line of code")
        checked.append(entry | {"at": at})
    return checked


def places(source: str, entry: dict[str, str]) -> list[str]:
    """The place in the mutant's name, ``line:column`` or in Python ``line``, for each occurrence of the entry's code."""
    code = [l.strip() for l in entry["code"].strip().splitlines()]
    lines = [l.rstrip() for l in source.splitlines()]
    bare = [l.strip() for l in lines]
    ends = [i + len(code) for i in range(len(bare) - len(code) + 1) if bare[i:i + len(code)] == code]
    if entry["file"].endswith(".py"):
        return [str(end) for end in ends]
    return [f"{end}:{len(lines[end - 1]) - len(entry['at']) + 1}" for end in ends]


def list_dir(file: str) -> str | None:
    """The directory whose list explains the mutants of `file`: its crate or the hive's tree."""
    if file.startswith(f"{HIVE}/hive/"):
        return HIVE
    return file.split("/src/", 1)[0] if "/src/" in file else None


def listed_name(name: str) -> str:
    """The name of a mutant as an entry gives it: one of mutmut loses its number and the note on coverage."""
    return MUTMUT_NAME.sub(r"\1\2: ", name, count=1)


def listed(directory: str, root: Path) -> list[Listed]:
    """The entries of the list in `directory`."""
    path = root / directory / LIST_NAME
    found: list[Listed] = []
    for entry in read_list(path):
        file = f"{directory}/{entry['file']}"
        source = root / file
        at = places(source.read_text(encoding="utf-8"), entry) if source.is_file() else []
        fault = "" if len(at) == 1 else f"its code occurs {len(at)} times in the file, not once"
        name = f"{file}: {entry['change']}" if fault else f"{file}:{at[0]}: {entry['change']}"
        if not fault and name in {e.name for e in found}:
            raise ListError(f"{path}: two entries for {name}")
        found.append(Listed(file, name, " ".join(entry["reason"].split()), fault))
    return found


def explain(entries: list[Listed], missed: set[str], tested: dict[str, str]) -> tuple[dict[str, str], list[str]]:
    """(reason per explained missed mutant, one line per stale entry)."""
    names: dict[str, list[str]] = defaultdict(list)
    for name in sorted(missed | set(tested)):
        names[listed_name(name)].append(name)
    explained: dict[str, str] = {}
    stale = []
    for entry in entries:
        mutants = names.get(entry.name, [])
        left = [n for n in mutants if n in missed]
        explained |= dict.fromkeys(left, entry.reason)
        if not left:
            why = entry.fault or ", ".join(tested[n] for n in mutants) or "not among the tested mutants"
            stale.append(f"`{entry.name}`: {why}")
    return explained, stale


def check_lists(root: Path) -> int:
    """Name every fault of the lists under `root`; 1 when there is one."""
    paths = [p.relative_to(root) for p in sorted(root.rglob(LIST_NAME)) if "target" not in p.relative_to(root).parts]
    faults, count = [], 0
    for path in paths:
        try:
            entries = listed(path.parent.as_posix(), root)
        except ListError as e:
            faults.append(str(e))
            continue
        count += len(entries)
        faults += [f"{path}: `{e.name}`: {e.fault}" for e in entries if e.fault]
    for fault in faults:
        print(f"::error title=mutants::{fault}")
    print(f"{len(paths)} lists of equivalent mutants, {count} entries, {len(faults)} faults")
    return 1 if faults else 0


def merge(src: Path, out: Path, root: Path = ROOT) -> int:
    out.mkdir(parents=True, exist_ok=True)
    shards = sorted(p for p in src.iterdir() if p.is_dir()) if src.is_dir() else []
    totals: Counter = Counter()
    per_file: dict[str, Counter] = defaultdict(Counter)
    missed, timeouts, gaps = set(), set(), []
    tested: dict[str, str] = {}
    parts: dict[str, list[str]] = {}
    for shard in shards:
        found = list(shard.rglob("outcomes.json"))
        if not found:
            gaps.append(shard.name)
            continue
        base = found[0].parent
        # cargo-mutants' own text lists are the reference names (they match -F).
        missed.update(names_from_txt(base / "missed.txt"))
        timeouts.update(names_from_txt(base / "timeout.txt"))
        for name, summary in outcomes(found[0]):
            totals[summary] += 1
            tested[name] = summary
            per_file[name.split(":", 1)[0]][summary] += 1
        parts |= json.loads(found[0].read_text(encoding="utf-8")).get("functions", {})
    directories = sorted({d for f in per_file if (d := list_dir(f)) is not None and (root / d / LIST_NAME).exists()})
    entries = [e for d in directories for e in listed(d, root)
               if d != HIVE or e.file in per_file and (e.file not in parts or e.name.split(": ")[1] in parts[e.file])]
    explained, stale = explain(entries, missed, tested)
    suspicious = sorted(n for n, summary in tested.items() if summary == "Suspicious")
    (out / "missed.txt").write_text("".join(f"{n}\n" for n in sorted(missed)), encoding="utf-8")
    (out / "missed.re").write_text("".join(f"^{re.escape(n)}$\n" for n in sorted(missed)), encoding="utf-8")
    lines = ["# Mutation testing", "", f"Shards: {len(shards)}, without results: {len(gaps)} {gaps}", "",
             "| Outcome | Mutants |", "|---|---|"]
    lines += [f"| {k} | {v} |" for k, v in sorted(totals.items())]
    lines += ["", "| File | caught | missed | timeout | unviable |", "|---|---|---|---|---|"]
    for f, c in sorted(per_file.items()):
        lines.append(f"| `{f}` | {c['CaughtMutant']} | {c['MissedMutant']} | {c['Timeout']} | {c['Unviable']} |")
    count = f"{len(missed)} missed"
    if directories:
        unexplained = sorted(missed - set(explained))
        count += f" ({len(unexplained)} unexplained, {len(explained)} explained), {len(stale)} stale entries"
        lines += ["", f"## Missed, unexplained ({len(unexplained)})", ""] + [f"- `{n}`" for n in unexplained]
        lines += ["", f"## Missed, explained ({len(explained)})", ""]
        lines += [f"- `{n}`: {reason}" for n, reason in sorted(explained.items())]
        lines += ["", f"## Stale entries of the lists ({len(stale)})", ""] + [f"- {s}" for s in stale]
    else:
        lines += ["", f"## Missed ({len(missed)})", ""] + [f"- `{n}`" for n in sorted(missed)]
    lines += ["", f"## Timed out ({len(timeouts)})", ""] + [f"- `{n}`" for n in sorted(timeouts)]
    if suspicious:
        lines += ["", f"## Suspicious ({len(suspicious)})", ""] + [f"- `{n}`" for n in suspicious]
    text = "\n".join(lines) + "\n"
    (out / "summary.md").write_text(text, encoding="utf-8")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    print(f"::notice title=mutants::{sum(totals.values())} mutants, {count}, "
          f"{len(timeouts)} timed out, {len(gaps)} shards without results")
    return 0


def survivors(missed_file: Path, second: Path, out: Path) -> int:
    out.mkdir(parents=True, exist_ok=True)
    first = set(names_from_txt(missed_file))
    again = set()
    for p in second.rglob("missed.txt"):
        again.update(names_from_txt(p))
    tested: dict[str, str] = {}
    for p in second.rglob("outcomes.json"):
        tested.update(outcomes(p))
    left = sorted(first & again)
    caught = sorted(n for n in first - again if tested.get(n) == "CaughtMutant")
    other = sorted(n for n in first - again if n in tested and tested[n] != "CaughtMutant")
    untested = sorted(first - set(tested) - again)
    (out / "survivors.txt").write_text("".join(f"{n}\n" for n in left), encoding="utf-8")
    text = (f"# Survivors after the strong tests\n\n{len(first)} missed in the first pass, "
            f"{len(left)} still missed, {len(caught)} caught, {len(other)} timed out or unviable, "
            f"{len(untested)} not re-tested (time limit).\n\n"
            + "".join(f"- `{n}`\n" for n in left)
            + ("\n## Not re-tested\n\n" + "".join(f"- `{n}`\n" for n in untested) if untested else ""))
    (out / "survivors.md").write_text(text, encoding="utf-8")
    if os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as f:
            f.write(text)
    print(f"::notice title=mutant survivors::{len(left)} of {len(first)} survive the strong tests; "
          f"{len(caught)} caught; {len(untested)} not re-tested")
    return 0


def main(argv: list[str], root: Path = ROOT) -> int:
    if len(argv) == 3 and argv[0] == "merge":
        try:
            return merge(Path(argv[1]), Path(argv[2]), root)
        except ListError as e:
            print(f"::error title=mutants::{e}")
            return 1
    if argv == ["lists"]:
        return check_lists(root)
    if len(argv) == 4 and argv[0] == "survivors":
        return survivors(Path(argv[1]), Path(argv[2]), Path(argv[3]))
    print("usage: mutants_summary.py merge DIR OUT | survivors MISSED OUTCOMES_DIR OUT | lists",
          file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
