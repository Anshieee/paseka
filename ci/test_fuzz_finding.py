"""Unit tests of ci/fuzz_finding.py: `python3 -m unittest ci.test_fuzz_finding`.

The log is shaped as `cargo fuzz run` prints a Rust panic under ASan (libfuzzer-sys 0.4); `gh` is
replaced by a fake that records its calls.
"""

import base64
import hashlib
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from ci import fuzz_finding as ff

LOG = """\x1b[1m\x1b[32m   Compiling\x1b[0m paseka-fuzz v0.0.0
INFO: Running with entropic power schedule (0xFF, 100).
#1024	pulse  cov: 120 ft: 300 corp: 40/2Kb exec/s: 512 rss: 60Mb
thread '<unnamed>' panicked at fuzz_targets/canonical_seal.rs:12:5:
demo: a panic put in on purpose
stack backtrace:
   0: rust_begin_unwind
   1: core::panicking::panic_fmt
==4242== ERROR: libFuzzer: deadly signal
    #0 0x55d0 in __sanitizer_print_stack_trace
    #1 0x55d1 in fuzzer::PrintStackTrace()
NOTE: libFuzzer has rudimentary signal handlers.
SUMMARY: libFuzzer: deadly signal
MS: 2 ChangeByte-InsertByte-; base unit: 0000
artifact_prefix='../artifacts/'; Test unit written to ../artifacts/crash-abc
"""


class Stack(unittest.TestCase):
    def test_cuts_from_the_panic_to_summary_without_colours(self):
        s = ff.stack(LOG)
        self.assertTrue(s.startswith("thread '<unnamed>' panicked at fuzz_targets/canonical_seal.rs:12:5:"))
        self.assertTrue(s.endswith("SUMMARY: libFuzzer: deadly signal"))
        self.assertIn("demo: a panic put in on purpose", s)
        self.assertNotIn("\x1b", s)
        self.assertNotIn("Test unit written", s)

    def test_frames_without_symbols_are_folded(self):
        log = "panicked at a\n==1== ERROR: libFuzzer: deadly signal\n" \
              "    #0 0x5615  (/w/canonical_seal+0x129781) (BuildId: d1dd)\n" \
              "    #1 0x5616  (/lib/libc.so.6+0x4532f) (BuildId: 8ceb)\n" \
              "    #2 0x5617 in fuzzer::PrintStackTrace() FuzzerUtil.cpp:210\nSUMMARY: libFuzzer: deadly signal\n"
        s = ff.stack(log).splitlines()
        self.assertEqual(s[2], "    (2 frames without symbols, see the run's log)")
        self.assertIn("fuzzer::PrintStackTrace", s[3])
        self.assertNotIn("BuildId", "\n".join(s))

    def test_timeout_report(self):
        log = "x\nALARM: working on the last Unit for 21 seconds\n  and the timeout value is 20\n" \
              "==1== ERROR: libFuzzer: timeout after 21 seconds\nSUMMARY: libFuzzer: timeout\nafter\n"
        s = ff.stack(log)
        self.assertTrue(s.startswith("ALARM"))
        self.assertTrue(s.endswith("SUMMARY: libFuzzer: timeout"))

    def test_no_report_keeps_the_tail_and_long_reports_are_cut(self):
        self.assertEqual(ff.stack("a\nb\n"), "a\nb")
        long = "panicked at x\n" + "\n".join(f"  {i}: f" for i in range(1000)) + "\nSUMMARY: x\n"
        s = ff.stack(long).splitlines()
        self.assertLessEqual(len(s), ff.MAX_STACK_LINES + 1)
        self.assertIn("lines cut", "\n".join(s))
        self.assertEqual(s[-1], "SUMMARY: x")


class Findings(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.art = self.root / "artifacts"
        self.art.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_kinds_and_the_minimised_input(self):
        (self.art / "crash-aaa").write_bytes(b"0123456789")
        (self.art / "crash-aaa.tmin.log").write_text("log")
        (self.art / "oom-bbb").write_bytes(b"x")
        (self.art / "timeout-ccc").write_bytes(b"y")
        (self.art / "slow-unit-ddd").write_bytes(b"z")
        tmin = self.root / "fuzz" / "artifacts" / "t"
        tmin.mkdir(parents=True)
        (tmin / "minimized-from-aaa").write_bytes(b"01")
        self.assertEqual([p.name for p in ff.collect(self.art, tmin)], ["minimized-from-aaa"])
        got = {f.original.name: (f.kind, f.input.name) for f in ff.findings(self.art)}
        self.assertEqual(got, {"crash-aaa": ("crash", "minimized-from-aaa"), "oom-bbb": ("oom", "oom-bbb"),
                               "timeout-ccc": ("timeout", "timeout-ccc"),
                               "slow-unit-ddd": ("slow unit", "slow-unit-ddd")})
        crash = next(f for f in ff.findings(self.art) if f.kind == "crash")
        self.assertEqual(crash.sha256, hashlib.sha256(b"01").hexdigest())

    def test_no_tmin_dir_and_no_findings(self):
        self.assertEqual(ff.collect(self.art, self.root / "missing"), [])
        self.assertEqual(ff.findings(self.art), [])
        self.assertEqual(ff.findings(self.root / "missing"), [])

    def test_body_inlines_a_small_input_and_links_a_large_one(self):
        (self.art / "crash-aaa").write_bytes(b"\x00\xffdemo")
        f = ff.findings(self.art)[0]
        b = ff.body("canonical_seal", f, ff.stack(LOG), "https://run", "https://artifact")
        self.assertTrue(b.startswith(ff.marker("canonical_seal", f.sha256)))
        self.assertIn(base64.b64encode(b"\x00\xffdemo").decode(), b)
        self.assertIn("cargo fuzz run -O --debug-assertions canonical_seal ../crash-aaa", b)
        self.assertIn("[`fuzz-findings-canonical_seal`](https://artifact)", b)
        self.assertIn("https://run", b)
        self.assertIn("#[test]", b)
        self.assertIn("demo: a panic put in on purpose", b)
        self.assertIn("**crash**", b)
        (self.art / "oom-big").write_bytes(b"a" * (ff.MAX_INLINE + 1))
        big = next(f for f in ff.findings(self.art) if f.kind == "oom")
        b = ff.body("t", big, "", "https://run", "https://artifact")
        self.assertIn("more than 4096 to inline", b)
        self.assertNotIn(base64.b64encode(b"aaaa").decode() * 3, b)


class Report(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.art = root / "artifacts"
        self.art.mkdir()
        (self.art / "crash-aaa").write_bytes(b"boom")
        self.log = root / "fuzz.log"
        self.log.write_text(LOG)
        self.sha = hashlib.sha256(b"boom").hexdigest()
        self.env = mock.patch.dict(os.environ, {"GITHUB_REPOSITORY": "o/r", "RUN_URL": "https://run",
                                                "ARTIFACT_URL": "https://artifact"})
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.tmp.cleanup()

    def run_with(self, issues):
        calls = []

        def fake(*args, input=None):
            calls.append((args, input))
            if args[:2] == ("label", "list"):
                return json.dumps([{"name": "bug"}, {"name": "area/ci"}])
            if args[:2] == ("issue", "list"):
                return json.dumps(issues)
            if args[:2] == ("issue", "create"):
                return "https://github.com/o/r/issues/7\n"
            return ""

        with mock.patch.object(ff, "gh", fake):
            self.assertEqual(ff.report("canonical_seal", self.art, self.log), 0)
        return calls

    def test_opens_an_issue_and_creates_the_missing_label(self):
        calls = self.run_with([{"number": 3, "body": ff.marker("canonical_seal", "0" * 64)},
                               {"number": 4, "body": ff.marker("other", self.sha)}])
        verbs = [c[0][:2] for c in calls]
        self.assertIn(("label", "create"), verbs)
        created = next(c for c in calls if c[0][:2] == ("label", "create"))
        self.assertEqual(created[0][2], "fuzz")
        issue = next(c for c in calls if c[0][:2] == ("issue", "create"))
        self.assertIn("bug,area/ci,fuzz", issue[0])
        self.assertIn(f"fuzz: crash in canonical_seal ({self.sha[:12]})", issue[0])
        self.assertIn(ff.marker("canonical_seal", self.sha), issue[1])
        self.assertNotIn(("issue", "comment"), verbs)

    def test_comments_on_the_open_issue_of_the_same_input(self):
        calls = self.run_with([{"number": 9, "body": "x\n" + ff.marker("canonical_seal", self.sha)}])
        verbs = [c[0][:2] for c in calls]
        self.assertNotIn(("issue", "create"), verbs)
        comment = next(c for c in calls if c[0][:2] == ("issue", "comment"))
        self.assertEqual(comment[0][2], "9")
        self.assertIn("https://run", comment[1])

    def test_a_failure_without_a_finding_opens_nothing(self):
        (self.art / "crash-aaa").unlink()
        self.assertEqual(self.run_with([]), [])


if __name__ == "__main__":
    unittest.main()
