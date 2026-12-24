"""Mutation testing of the Python hive with mutmut, for the workflow `hive-mutants` (ADR-0197).

``python3 ci/hive_mutants.py plan [MODULES]`` prints the JSON list of shard names. MODULES holds file
names of ``hive-py/hive/`` separated by spaces or commas; empty means every module. ``dispatcher.py:claim``
is only the functions and methods of that name in the module; a name mutmut cannot mutate there is an error.

``python3 ci/hive_mutants.py stage DIR SHARD [MODULES]`` writes into DIR the tree in which
``mutmut run`` tests the functions of that shard.

``python3 ci/hive_mutants.py baseline DIR`` runs the unmutated suite of that tree to its end with the
pytest options of mutmut's runs, so that one run names every test they break.

``python3 ci/hive_mutants.py convert DIR OUT [MODULES]`` writes mutmut's results in DIR as the
``outcomes.json``, ``missed.txt`` and ``timeout.txt`` of cargo-mutants, which
``ci/mutants_summary.py merge`` reads, and ``tests.json``: the test that killed each caught mutant, and each
failure under a mutant that did not repeat. ``functions`` in ``outcomes.json`` names the functions MODULES
picks in each module it does not take whole. It fails when no mutant was tested.

``python3 ci/hive_mutants.py chance SHARDS`` prints the summary's section on the failures that did not repeat,
counted by test over every ``SHARDS/*/tests.json``.
"""

from __future__ import annotations

import ast
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tomllib
from collections import Counter
from itertools import groupby
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parent.parent
# A shard of this many syntax nodes has about a thousand mutants.
SHARD_NODES = 3000
PRAGMA = "  # pragma: no mutate block"
NO_TEST = "no covering test"
# The plugin that repeats a failed test under a mutant, and the file it appends each failure to.
PLUGIN = "hive_mutants_repeat"
FAILURES = "failures.jsonl"
MAX_CHANGE = 60
# How much of the equal text stays before the change in a line that is cut.
CONTEXT = 20
DIGEST_LEN = 8

# Exit codes of a mutant's test process, as mutmut 3.10 reads them; any other one is Suspicious.
OUTCOMES = {
    None: "NotChecked",
    0: "MissedMutant",
    1: "CaughtMutant",
    3: "CaughtMutant",
    5: "MissedMutant",
    33: "MissedMutant",
    2: "Interrupted",
    34: "Skipped",
    24: "Timeout",
    36: "Timeout",
    152: "Timeout",
    255: "Timeout",
    -24: "Timeout",
    -9: "Segfault",
    -11: "Segfault",
}
UNCOVERED = (5, 33)

CONFIG = """\
[tool.mutmut]
source_paths = ["hive"]
also_copy = ["scripts", "texts", "config.example.toml", "{plugin}.py"]
only_mutate = {only}
pytest_add_cli_args_test_selection = ["tests"]
# A worker leaves by os._exit, so pytest removes a passed test's directory only under this policy.
pytest_add_cli_args = ["-p", "{plugin}", "-p", "no:cacheprovider", "-o", "tmp_path_retention_policy=failed"]
# The default isolation waits for any child and fails on one that a hive test left behind.
process_isolation = "forkserver"
# A test that waits up to 60 s for what a mutant broke fails twice within the limit, multiplier * (constant + usual time).
timeout_multiplier = 4.0
timeout_constant = 30.0
# `string.wrap` already changes every string; a change of case is no change to SQL.
disable_mutation_types = ["string.lower", "string.upper"]
"""


class Function(NamedTuple):
    module: str
    mangled: str
    node: ast.FunctionDef


def functions(source: Path, module: str) -> list[Function]:
    """The functions of a module that mutmut can mutate: top-level ones and methods of top-level classes, with no
    decorator or only `staticmethod` or `classmethod`."""
    found = []
    for node in ast.parse((source / module).read_text(encoding="utf-8")).body:
        if isinstance(node, ast.ClassDef):
            methods = [f for f in node.body if isinstance(f, ast.FunctionDef)]
            found += [Function(module, f"xǁ{node.name}ǁ{f.name}", f) for f in methods]
        elif isinstance(node, ast.FunctionDef):
            found.append(Function(module, f"x_{node.name}", node))
    allowed = ([], ["staticmethod"], ["classmethod"])
    return [f for f in found if [ast.unparse(d) for d in f.node.decorator_list] in allowed]


def parse_modules(modules: str) -> dict[str, set[str] | None]:
    """The function names MODULES picks in each module it names; None is the whole module."""
    picked: dict[str, set[str] | None] = {}
    for word in modules.replace(",", " ").split():
        module, colon, function = word.partition(":")
        if not colon:
            picked[module] = None
        elif (names := picked.setdefault(module, set())) is not None:
            names.add(function)
    return picked


def selected(source: Path, modules: str) -> dict[str, list[Function]]:
    """The functions to mutate in each module of MODULES, in source order."""
    known = sorted(p.name for p in source.glob("*.py"))
    picked = parse_modules(modules) or dict.fromkeys(known)
    if unknown := sorted(set(picked) - set(known)):
        raise SystemExit(f"no such module in {source}: {', '.join(unknown)}")
    found, wrong = {}, []
    for module in sorted(picked):
        found[module], names = functions(source, module), picked[module]
        if names is not None:
            wrong += [f"{module}:{name}" for name in sorted(names - {f.node.name for f in found[module]})]
            found[module] = [f for f in found[module] if f.node.name in names]
    if wrong:
        raise SystemExit(f"no function that mutmut can mutate: {', '.join(wrong)}")
    return found


def shards(source: Path, modules: str) -> dict[str, list[Function]]:
    """The functions MODULES selects in source order, cut into runs of about SHARD_NODES nodes."""
    placed, total = [], 0
    for function in (f for found in selected(source, modules).values() for f in found):
        nodes = sum(1 for _ in ast.walk(function.node))
        placed.append((total + nodes // 2, function))
        total += nodes
    if not placed:
        raise SystemExit(f"no function to mutate in: {modules}")
    count = -(-total // SHARD_NODES)
    runs = [[f for _, f in run] for _, run in groupby(placed, key=lambda p: p[0] * count // total)]
    return {f"{i:02}": run for i, run in enumerate(runs, 1)}


def header_line(lines: list[str], node: ast.FunctionDef) -> int:
    """The 1-based line that ends the signature of `node`."""
    first = node.body[0]
    line = min([first.lineno, *(d.lineno for d in getattr(first, "decorator_list", []))])
    if line == node.lineno:
        return line
    line -= 1
    while not lines[line - 1].strip() or lines[line - 1].lstrip().startswith("#"):
        line -= 1
    return line


def stage(hive: Path, contracts: Path, dest: Path, shard: list[Function]) -> None:
    """Copy the hive and its tests to `dest`, every function outside `shard` marked as not to be mutated."""
    clean = shutil.ignore_patterns("__pycache__")
    # The tests find contracts/ beside the directory that holds hive/, and mutmut runs them in dest/mutants.
    shutil.copytree(contracts, dest / "contracts", ignore=clean)
    for name in ("hive", "tests", "scripts", "texts"):
        shutil.copytree(hive / name, dest / name, ignore=clean)
    shutil.copy(hive / "config.example.toml", dest)
    shutil.copy(ROOT / "ci" / f"{PLUGIN}.py", dest)
    (dest / FAILURES).touch()
    wanted = {(f.module, f.node.lineno) for f in shard}
    modules = sorted({f.module for f in shard})
    for module in modules:
        path = dest / "hive" / module
        lines = path.read_text(encoding="utf-8").split("\n")
        for f in functions(dest / "hive", module):
            if (module, f.node.lineno) not in wanted:
                lines[header_line(lines, f.node) - 1] += PRAGMA
        path.write_text("\n".join(lines), encoding="utf-8")
    only = json.dumps([f"hive/{m}" for m in modules])
    (dest / "pyproject.toml").write_text(CONFIG.format(only=only, plugin=PLUGIN), encoding="utf-8")


def baseline(staged: Path) -> int:
    """The exit code of pytest over an unmutated copy that lies in `staged` as mutmut's copy does."""
    config = tomllib.loads((staged / "pyproject.toml").read_text(encoding="utf-8"))["tool"]["mutmut"]
    copy = staged / "baseline"
    for name in (*config["source_paths"], *config["also_copy"], "tests"):
        if (staged / name).is_dir():
            shutil.copytree(staged / name, copy / name)
        else:
            shutil.copy(staged / name, copy / name)
    options = [*config["pytest_add_cli_args_test_selection"], *config["pytest_add_cli_args"]]
    return subprocess.run([sys.executable, "-m", "pytest", "--rootdir=.", "-q", *options], cwd=copy).returncode


def change(original: list[str], mutated: list[str]) -> tuple[int, str]:
    """The index of the first line that differs, and the differing lines as `old -> new`; when they are
    cut, a digest of the whole texts follows, so that different changes never read the same."""
    start = min(len(os.path.commonprefix([original, mutated])), len(original) - 1)
    old, new = original[start:], mutated[start:]
    while len(old) > 1 and len(new) > 1 and old[-1] == new[-1]:
        old, new = old[:-1], new[:-1]
    texts = [" ".join(" ".join(lines).split()).replace("`", "'") for lines in (old, new)]
    digest = ""
    if max(map(len, texts)) > MAX_CHANGE:
        digest = f" ({hashlib.sha256(' -> '.join(texts).encode()).hexdigest()[:DIGEST_LEN]})"
        skipped = max(0, len(os.path.commonprefix(texts)) - CONTEXT)
        texts = [("..." if skipped else "") + t[skipped : skipped + MAX_CHANGE] for t in texts]
    return start, " -> ".join(texts) + digest


def mutants(staged: Path, module: str) -> list[tuple[str, str, int | None]]:
    """(mutmut's key, name, exit code) of each mutant of a module; the name starts with the file and the line."""
    path = staged / "mutants" / "hive" / module
    codes = json.loads(Path(f"{path}.meta").read_text(encoding="utf-8"))["exit_code_by_key"]
    if not codes:
        return []
    spans = json.loads(Path(f"{path}.spans").read_text(encoding="utf-8"))["spans"]
    lines = path.read_text(encoding="utf-8").split("\n")
    first_line = {f.mangled: f.node.lineno for f in functions(staged / "hive", module)}

    def copy(name: str, function: str) -> list[str]:
        """The generated copy `name` of a function from its `def` line on, under the function's own name."""
        start, end = spans[name]
        text = lines[start - 1 : end]
        at = next(i for i, line in enumerate(text) if line.lstrip().startswith(f"def {name}("))
        return [text[at].replace(name, function, 1), *text[at + 1 :]]

    out = []
    for key, code in codes.items():
        local = key.rpartition(".")[2]
        function = local.rpartition("__mutmut_")[0]
        offset, text = change(copy(f"{function}__mutmut_orig", function), copy(local, function))
        note = f"{NO_TEST}: " if code in UNCOVERED else ""
        out.append((key, f"hive-py/hive/{module}:{first_line[function] + offset}: {note}{key}: {text}", code))
    return out


def convert(staged: Path, out: Path, modules: str = "") -> None:
    results = [r for meta in sorted((staged / "mutants" / "hive").glob("*.py.meta"))
               for r in mutants(staged, meta.name.removesuffix(".meta"))]
    if all(code is None or code in UNCOVERED for _, _, code in results):
        raise SystemExit(f"no mutant was tested in {staged}")
    failures = [json.loads(line) for line in (staged / FAILURES).read_text(encoding="utf-8").splitlines()]
    killers = {f["mutant"]: f["test"] for f in failures if f["repeated"]}
    named, killed = [], {}
    for key, name, code in results:
        outcome = OUTCOMES.get(code, "Suspicious")
        if outcome == "CaughtMutant":
            if key in killers:
                killed[name] = killers[key]
            else:
                # pytest itself failed, not a test twice.
                outcome = "Suspicious"
        named.append((name, outcome))
    names = {key: name for key, name, _ in results}
    chance = [{"test": f["test"], "mutant": names[f["mutant"]]} for f in failures if not f["repeated"]]
    out.mkdir(parents=True, exist_ok=True)
    for file, outcome in (("missed.txt", "MissedMutant"), ("timeout.txt", "Timeout")):
        (out / file).write_text("".join(f"{n}\n" for n, o in named if o == outcome), encoding="utf-8")
    picked = parse_modules(modules)
    functions_of = {f"hive-py/hive/{module}": [f"hive.{module.removesuffix('.py')}.{f.mangled}" for f in found]
                    for module, found in selected(staged / "hive", modules).items() if picked.get(module) is not None}
    doc = {"functions": functions_of,
           "outcomes": [{"scenario": {"Mutant": {"name": n}}, "summary": o} for n, o in named]}
    (out / "outcomes.json").write_text(json.dumps(doc), encoding="utf-8")
    tests = json.dumps({"killed": killed, "chance": chance}, ensure_ascii=False, indent=1)
    (out / "tests.json").write_text(tests, encoding="utf-8")


def chance_section(shards: Path) -> str:
    """Markdown that names each test with a failure that did not repeat and counts these failures, most first."""
    counts = Counter(f["test"].replace("`", "'") for path in shards.glob("*/tests.json")
                     for f in json.loads(path.read_text(encoding="utf-8"))["chance"])
    rows = [f"- `{test}`: {n}\n" for test, n in sorted(counts.items(), key=lambda c: (-c[1], c[0]))]
    return (f"\n## Failed by chance ({len(counts)})\n\n"
            "Tests that failed under a mutant and passed when repeated, with how often; such a failure kills no mutant.\n\n"
            + "".join(rows))


def main(argv: list[str]) -> int:
    hive = ROOT / "hive-py"
    match argv:
        case ["plan", *modules] if len(modules) <= 1:
            print(json.dumps(list(shards(hive / "hive", "".join(modules)))))
        case ["stage", dest, shard, *modules] if len(modules) <= 1:
            stage(hive, ROOT / "contracts", Path(dest), shards(hive / "hive", "".join(modules))[shard])
        case ["baseline", staged]:
            return baseline(Path(staged))
        case ["convert", staged, out, *modules] if len(modules) <= 1:
            convert(Path(staged), Path(out), "".join(modules))
        case ["chance", shards_dir]:
            print(chance_section(Path(shards_dir)), end="")
        case _:
            print(__doc__, file=sys.stderr)
            return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
