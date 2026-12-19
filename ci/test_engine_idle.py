"""Unit tests of the environment the engine drivers give the workspace's programs:
`python3 -m unittest ci.test_engine_idle`.

The drivers once removed a fixed list of 22 engine settings, while the engine reads about 90
variables under PASEKA_ names, so a setting inherited from the runner could change a measured
run. Every PASEKA_ variable must go."""

import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from engine_idle import scrubbed_env  # noqa: E402

KEPT = {"PATH": "/usr/bin:/bin", "HOME": "/tmp/home", "LANG": "C.UTF-8", "PASEKAX": "1"}


class ScrubbedEnv(unittest.TestCase):
    def test_every_setting_of_the_workspace_goes(self):
        settings = {
            "PASEKA_ENGINE_JOURNAL": "/tmp/journal",
            "PASEKA_ENGINE_MAX_STEPS": "3",
            "PASEKA_NIGHT_ROUTE": "night",
            "PASEKA_GARDEN_CORE_FILE": "/tmp/core",
            "PASEKA_INBOX_SOCKET": "/tmp/inbox.sock",
            "PASEKA_SECRET_TOKEN": "x",
            "INVOCATION_ID": "0123",
        }
        self.assertEqual(scrubbed_env({**KEPT, **settings}), KEPT)

    def test_without_an_argument_it_reads_the_process_environment(self):
        env = scrubbed_env()
        self.assertFalse([k for k in env if k.startswith("PASEKA_") or k == "INVOCATION_ID"])
        self.assertEqual(env.get("PATH"), os.environ.get("PATH"))


if __name__ == "__main__":
    unittest.main()
