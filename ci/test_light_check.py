"""Unit tests of ci/light_check.py: `python3 -m unittest ci.test_light_check`."""

import unittest

from ci.light_check import plan, shell_changed

FMT = ["fmt", "--all", "--check"]


def planned(*changed: str) -> list[list[str]]:
    return [step.argv[1:] for step in plan(list(changed), "cargo")]


def metadata(manifest: str) -> list[str]:
    return ["metadata", "--locked", "--format-version", "1", "--manifest-path", manifest]


class Plan(unittest.TestCase):
    def test_code_docs_and_other_paths_plan_only_fmt(self):
        cases = {
            "one crate": ["crates/garden/src/lib.rs"],
            "two crates": ["crates/core/src/main.rs", "crates/garden-embed/Cargo.toml"],
            "docs only": ["docs/dev/roadmap.md", "README.md"],
            "outside every member": ["contracts/index.json", "deploy/bootstrap.sh", "ci/x.py",
                                     "fuzz/src/lib.rs", "Cargo.toml"],
        }
        for name, changed in cases.items():
            with self.subTest(name):
                self.assertEqual(planned(*changed), [FMT])

    def test_root_lock_only(self):
        steps = plan(["Cargo.lock"], "cargo")
        self.assertEqual([step.argv[1:] for step in steps], [FMT, metadata("Cargo.toml")])
        self.assertTrue(steps[-1].quiet)
        self.assertFalse(steps[0].quiet)

    def test_fuzz_lock_only(self):
        for lock, manifest in (("fuzz/Cargo.lock", "fuzz/Cargo.toml"),
                               ("fuzz/replay/Cargo.lock", "fuzz/replay/Cargo.toml")):
            with self.subTest(lock):
                self.assertEqual(planned(lock), [FMT, metadata(manifest)])

    def test_both_locks(self):
        self.assertEqual(planned("fuzz/Cargo.lock", "Cargo.lock"),
                         [FMT, metadata("Cargo.toml"), metadata("fuzz/Cargo.toml")])



class Shellcheck(unittest.TestCase):
    SCRIPTS = ["ci/release.sh", "deploy/bootstrap.sh", "deploy/install.sh"]

    def test_changed_shell_script_plans_shellcheck_over_all_scripts(self):
        steps = plan(["deploy/bootstrap.sh"], "cargo", "shellcheck", self.SCRIPTS)
        self.assertEqual([step.argv for step in steps],
                         [["cargo", *FMT], ["shellcheck", *self.SCRIPTS]])
        self.assertFalse(steps[-1].quiet)

    def test_changed_ci_script_also_plans_shellcheck(self):
        steps = plan(["ci/release.sh", "README.md"], "cargo", "shellcheck", self.SCRIPTS)
        self.assertEqual(steps[-1].argv, ["shellcheck", *self.SCRIPTS])

    def test_no_shellcheck_on_path_plans_no_shellcheck_step(self):
        steps = plan(["deploy/bootstrap.sh"], "cargo", None, self.SCRIPTS)
        self.assertEqual([step.argv[1:] for step in steps], [FMT])

    def test_no_shell_change_plans_no_shellcheck_step(self):
        steps = plan(["crates/core/src/main.rs"], "cargo", "shellcheck", self.SCRIPTS)
        self.assertEqual([step.argv[1:] for step in steps], [FMT])

    def test_shell_changed_matches_only_top_level_ci_and_deploy_scripts(self):
        for path in ("ci/release.sh", "deploy/bootstrap.sh"):
            with self.subTest(path):
                self.assertTrue(shell_changed([path]))
        for path in ("ci/nested/release.sh", "deploy/nested/install.sh", "scripts/release.sh",
                     "ci/light_check.py", "deploy/.sh", "README.md"):
            with self.subTest(path):
                self.assertFalse(shell_changed([path]))


if __name__ == "__main__":
    unittest.main()
