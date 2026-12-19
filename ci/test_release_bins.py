"""Unit tests of ci/release_bins.py: `python3 -m unittest ci.test_release_bins`."""

import unittest
from pathlib import Path

from ci.release_bins import NOT_RELEASED, bash_array, check, install_bins, python_tuple

ROOT = Path(__file__).resolve().parent.parent

BINS = ["paseka", "paseka-connectors", "paseka-connectors-https", "paseka-priv"]
CONNECTORS = ["test", "gmail"]
BUILT = sorted([*BINS, "paseka-connector-test", "paseka-connector-gmail", *NOT_RELEASED])
LISTS = {
    "deploy/install.sh": ["paseka", "paseka-connectors", "paseka-connectors-https"],
    "ci/install_run.py": ["paseka", "paseka-connectors", "paseka-connectors-https"],
    "ci/release_assets_run.py": list(BINS),
}


class Check(unittest.TestCase):
    def test_every_binary_released_or_excused_passes(self):
        self.assertEqual(check(BUILT, BINS, CONNECTORS, LISTS), [])

    def test_a_new_bin_in_no_list_fails_naming_it(self):
        errors = check(sorted([*BUILT, "paseka-connector-calendar"]), BINS, CONNECTORS, LISTS)
        self.assertEqual([title for title, _ in errors], ["unreleased paseka-connector-calendar"])

    def test_a_listed_name_no_bin_builds_fails(self):
        errors = check([name for name in BUILT if name != "paseka-connector-gmail"], BINS,
                       CONNECTORS, LISTS)
        self.assertEqual([title for title, _ in errors], ["no [[bin]] paseka-connector-gmail"])

    def test_an_install_list_without_a_released_binary_fails(self):
        lists = dict(LISTS, **{"deploy/install.sh": ["paseka", "paseka-connectors"]})
        errors = check(BUILT, BINS, CONNECTORS, lists)
        self.assertEqual(len(errors), 1)
        self.assertIn("missing paseka-connectors-https", errors[0][1])

    def test_the_root_helper_is_in_no_install_list(self):
        lists = dict(LISTS, **{"ci/install_run.py": [*LISTS["ci/install_run.py"], "paseka-priv"]})
        errors = check(BUILT, BINS, CONNECTORS, lists)
        self.assertEqual([title for title, _ in errors], ["binaries of ci/install_run.py"])


class Parse(unittest.TestCase):
    def test_the_lists_of_this_checkout_parse_and_ship_the_google_connectors(self):
        release = (ROOT / "ci/release.sh").read_text()
        bins = bash_array(release, "BINS")
        self.assertIn("paseka-connectors-https", bins)
        self.assertIn("paseka-connector-custom", bins)
        self.assertEqual(bash_array(release, "CONNECTORS"), ["test", "gmail", "calendar"])
        installed = install_bins((ROOT / "deploy/install.sh").read_text())
        self.assertEqual(installed, [name for name in bins if name != "paseka-priv"])
        self.assertEqual(python_tuple((ROOT / "ci/install_run.py").read_text(), "BINS"), installed)
        self.assertEqual(
            python_tuple((ROOT / "ci/release_assets_run.py").read_text(), "BINARIES"), bins)


if __name__ == "__main__":
    unittest.main()
