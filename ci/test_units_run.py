"""Unit tests of ci/units_run.py's mode system: `python3 -m unittest ci.test_units_run`.

A base revision without deploy/systemd/system/paseka-engine.service was once only noted on the
base line and the mode went on with the candidate, a silent skip of the base's run; it must fail
the mode before anything is installed."""

import sys
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import units_run  # noqa: E402


def installed(*_args, **_kwargs):
    raise AssertionError("installed units for a base without the engine's unit")


class BaseAndCandidate(unittest.TestCase):
    def test_a_base_without_the_engine_unit_fails_the_mode(self):
        base = ("0123456789abcdef", {"paseka-qb-proxy.service": "[Unit]\n"})
        with mock.patch.object(units_run, "base_units", return_value=base), \
                mock.patch.object(units_run, "install_system", installed), \
                mock.patch.object(units_run, "install_script", installed), \
                self.assertRaises(units_run.Failure) as raised:
            units_run.base_and_candidate(None, {}, Path("/nonexistent"))
        self.assertEqual(str(raised.exception),
                         "base 0123456789ab has no deploy/systemd/system/paseka-engine.service")


if __name__ == "__main__":
    unittest.main()
