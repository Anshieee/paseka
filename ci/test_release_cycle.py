"""Unit tests of ci/release_cycle.py: `python3 -m unittest ci.test_release_cycle`."""

import io
import unittest
from contextlib import redirect_stderr, redirect_stdout

from ci.release_cycle import (
    CycleError,
    branch,
    candidate,
    cut,
    main,
    nightly,
    recent_cut,
    ref_failure,
    sort_key,
)

# The tags of the repository before the first nightly (2026-12-08).
ALPHAS = [f"v0.1.0-alpha.{n}" for n in range(1, 13)]


class Nightly(unittest.TestCase):
    def test_before_the_first_cut_it_leads_to_the_first_stable_release(self):
        tag = nightly(ALPHAS, "20261209")
        self.assertEqual(tag, "v0.1.0-nightly.20261209")
        self.assertGreater(sort_key(tag), sort_key("v0.1.0-alpha.12"))
        self.assertLess(sort_key(tag), sort_key("v0.1.0-rc.1"))
        self.assertLess(sort_key(tag), sort_key("v0.1.0"))

    def test_a_nightly_does_not_move_the_number_of_the_next(self):
        tags = ALPHAS + ["v0.1.0-nightly.20261209"]
        self.assertEqual(nightly(tags, "20261210"), "v0.1.0-nightly.20261210")

    def test_after_the_cut_it_leads_to_the_patch_after_the_candidate(self):
        tags = ALPHAS + ["v0.1.0-nightly.20261210", "v0.1.0-rc.1"]
        tag = nightly(tags, "20261211")
        self.assertEqual(tag, "v0.1.1-nightly.20261211")
        self.assertGreater(sort_key(tag), sort_key("v0.1.0-rc.1"))
        self.assertGreater(sort_key(tag), sort_key("v0.1.0"))

    def test_after_the_release_it_stays_on_the_next_patch(self):
        tags = ALPHAS + ["v0.1.0-rc.1", "v0.1.0-rc.2", "v0.1.0", "v0.1.1-nightly.20261211"]
        self.assertEqual(nightly(tags, "20261213"), "v0.1.1-nightly.20261213")

    def test_a_new_minor_moves_the_nightlies_after_it(self):
        tags = ["v0.1.4", "v0.2.0-rc.1"]
        self.assertEqual(nightly(tags, "20270108"), "v0.2.1-nightly.20270108")

    def test_other_names_are_ignored_and_nothing_is_an_error(self):
        self.assertEqual(nightly(["junk", "v1", "v0.1.0"], "20261213"), "v0.1.1-nightly.20261213")
        with self.assertRaises(CycleError):
            nightly(["junk"], "20261213")
        with self.assertRaises(CycleError):
            nightly(ALPHAS, "2026-12-13")

    def test_each_nightly_and_candidate_sorts_after_every_tag_before_it(self):
        # A Saturday's release is tagged after that night's nightly, which already leads to the
        # patch after it: the release sorts before it, as ADR-0153 orders them.
        week = ALPHAS[:]
        for day, extra in [
            ("20261209", None), ("20261210", "v0.1.0-rc.1"), ("20261211", None),
            ("20261212", "v0.1.0"), ("20261213", None), ("20261217", "v0.1.1-rc.1"),
            ("20261218", None),
        ]:
            tag = nightly(week, day)
            self.assertGreater(sort_key(tag), max(map(sort_key, week)), tag)
            week.append(tag)
            if extra:
                if "-rc." in extra:
                    self.assertGreater(sort_key(extra), max(map(sort_key, week)), extra)
                week.append(extra)


class Cut(unittest.TestCase):
    def test_the_first_cut_is_the_first_stable_release_on_a_new_branch(self):
        tags = ALPHAS + ["v0.1.0-nightly.20261210"]
        self.assertEqual(
            cut(tags, minor=False),
            {"version": "0.1.0", "branch": "release/0.1", "base": "v0.1.0-nightly.20261210"},
        )

    def test_a_weekly_cut_is_the_next_patch_on_the_same_branch(self):
        tags = ALPHAS + ["v0.1.0-rc.1", "v0.1.0", "v0.1.1-nightly.20261217"]
        self.assertEqual(
            cut(tags, minor=False), {"version": "0.1.1", "branch": "release/0.1", "base": "v0.1.0"}
        )

    def test_an_open_candidate_is_cut_again(self):
        tags = ["v0.1.0", "v0.1.1-rc.1"]
        self.assertEqual(cut(tags, minor=False)["version"], "0.1.1")

    def test_a_minor_starts_its_branch_at_the_last_release(self):
        tags = ["v0.1.3-rc.1", "v0.1.3", "v0.1.4-nightly.20270107"]
        self.assertEqual(
            cut(tags, minor=True), {"version": "0.2.0", "branch": "release/0.2", "base": "v0.1.3"}
        )

    def test_a_minor_is_refused_while_a_patch_candidate_is_open(self):
        with self.assertRaises(CycleError):
            cut(["v0.1.3", "v0.1.4-rc.1"], minor=True)


class Candidate(unittest.TestCase):
    def test_the_first_candidate_of_a_branch(self):
        self.assertEqual(candidate(ALPHAS, "release/0.1"), "v0.1.0-rc.1")

    def test_the_next_candidate_after_a_backport(self):
        tags = ALPHAS + ["v0.1.0-rc.1", "v0.1.0-rc.2"]
        self.assertEqual(candidate(tags, "release/0.1"), "v0.1.0-rc.3")

    def test_after_the_release_the_next_patch(self):
        tags = ["v0.1.0-rc.2", "v0.1.0", "v0.1.1-nightly.20261217"]
        self.assertEqual(candidate(tags, "release/0.1"), "v0.1.1-rc.1")

    def test_a_branch_only_sees_its_own_minor(self):
        tags = ["v0.1.3", "v0.2.0-rc.1", "v0.1.4-rc.1"]
        self.assertEqual(candidate(tags, "release/0.1"), "v0.1.4-rc.2")
        self.assertEqual(candidate(tags, "release/0.2"), "v0.2.0-rc.2")
        self.assertEqual(candidate(["v0.1.3"], "release/0.2"), "v0.2.0-rc.1")

    def test_rc_numbers_sort_numerically(self):
        tags = [f"v0.1.0-rc.{n}" for n in range(1, 11)]
        self.assertEqual(candidate(tags, "release/0.1"), "v0.1.0-rc.11")
        self.assertLess(sort_key("v0.1.0-rc.9"), sort_key("v0.1.0-rc.10"))

    def test_not_a_release_branch(self):
        with self.assertRaises(CycleError):
            candidate(ALPHAS, "main")


class Branch(unittest.TestCase):
    def test_the_highest_minor(self):
        names = ["refs/heads/release/0.9", "release/0.10", "main", "release/x"]
        self.assertEqual(branch(names), "release/0.10")

    def test_none(self):
        with self.assertRaises(CycleError):
            branch(["main"])


COMMIT = "1f" * 20
OBJECT = "a0" * 20


class RefFailure(unittest.TestCase):
    def test_a_branch_names_the_call_ref_and_sha_and_the_command_to_create_it(self):
        lines = ref_failure(
            "owner/repo", "git/refs", "refs/heads/release/0.2", COMMIT, "gh: Forbidden (HTTP 403)\n"
        )
        self.assertEqual(
            lines,
            [
                "::error title=release ref git/refs::POST repos/owner/repo/git/refs of "
                f"refs/heads/release/0.2 at {COMMIT} failed: gh: Forbidden (HTTP 403). Creating a "
                "release ref needs the paseka-bot App's installation with Contents RW and "
                "Workflows RW.",
                "Create it by hand with a token that may write contents and workflows "
                "(a maintainer's gh):",
                f"gh api repos/owner/repo/git/refs -f ref=refs/heads/release/0.2 -f sha={COMMIT}",
                "Then run cut.yml again: it opens the pull request.",
            ],
        )

    def test_a_failed_tag_object_gives_both_calls_of_the_tag(self):
        lines = ref_failure("owner/repo", "git/tags", "refs/tags/v0.2.0-rc.1", COMMIT, "HTTP 403")
        self.assertIn(
            f"git/tags of refs/tags/v0.2.0-rc.1 at commit {COMMIT} failed: HTTP 403.", lines[0]
        )
        self.assertEqual(
            lines[2:],
            [
                "object=$(gh api repos/owner/repo/git/tags -f tag=v0.2.0-rc.1 "
                f"-f message=v0.2.0-rc.1 -f object={COMMIT} -f type=commit --jq .sha)",
                'gh api repos/owner/repo/git/refs -f ref=refs/tags/v0.2.0-rc.1 -f sha="$object"',
                "Its push starts release.yml.",
            ],
        )

    def test_a_failed_tag_ref_points_the_command_at_the_tag_object(self):
        lines = ref_failure("owner/repo", "git/refs", "refs/tags/v0.2.0-rc.1", OBJECT)
        self.assertIn(f"git/refs of refs/tags/v0.2.0-rc.1 at {OBJECT} failed. Creating", lines[0])
        self.assertEqual(
            lines[2],
            f"gh api repos/owner/repo/git/refs -f ref=refs/tags/v0.2.0-rc.1 -f sha={OBJECT}",
        )

    def test_a_failed_token_says_what_the_installation_needs(self):
        lines = ref_failure("owner/repo", "token", "refs/tags/v0.2.0-rc.1", COMMIT)
        self.assertTrue(lines[0].startswith(
            f"::error title=release ref token::no paseka-bot token to create refs/tags/v0.2.0-rc.1 "
            f"at {COMMIT}. "
        ))
        self.assertIn("Contents RW and Workflows RW", lines[0])
        self.assertEqual(len(lines), 5)

    def test_the_answer_is_one_annotation_line(self):
        lines = ref_failure(
            "owner/repo", "git/refs", "refs/heads/release/0.2", COMMIT, "100%\r\n::x"
        )
        self.assertIn("failed: 100%25 ::x.", lines[0])

    def test_anything_but_a_release_ref_and_a_full_sha_is_refused(self):
        for repo, failed, ref, sha in [
            ("owner/repo", "git/refs", "refs/heads/main", COMMIT),
            ("owner/repo", "git/refs", "refs/tags/nightly", COMMIT),
            ("owner/repo", "git/refs", "release/0.2", COMMIT),
            ("owner/repo", "git/tags", "refs/heads/release/0.2", COMMIT),
            ("owner/repo", "git/refs", "refs/heads/release/0.2", COMMIT[:12]),
            ("owner/repo", "push", "refs/heads/release/0.2", COMMIT),
            ("owner/repo; rm", "git/refs", "refs/heads/release/0.2", COMMIT),
        ]:
            with self.subTest(ref=ref, failed=failed), self.assertRaises(CycleError):
                ref_failure(repo, failed, ref, sha)


class RecentCut(unittest.TestCase):
    # The pull requests into release/0.1 on 2026-12-17 (issue #999): a backport whose title holds
    # "release): cut", which GitHub's search for "release: cut" matched.
    BACKPORT = {
        "url": "https://github.com/o/r/pull/956",
        "title": "backport: ci(release): cut PR checks, backup Thursday crons (#955)",
        "headRefName": "backport/955-to-0.1",
    }
    CUT = {
        "url": "https://github.com/o/r/pull/1001",
        "title": "release: cut 0.1.3",
        "headRefName": "cut/0.1.3",
    }

    def test_a_backport_with_the_words_in_its_title_is_no_cut(self):
        self.assertEqual(recent_cut([self.BACKPORT]), "")

    def test_a_real_cut_in_the_window_is_found_beside_a_backport(self):
        self.assertEqual(recent_cut([self.BACKPORT, self.CUT]), self.CUT["url"])

    def test_a_cut_with_head_main_counts(self):
        old = {"url": "u855", "title": "release: cut 0.1.1", "headRefName": "main"}
        self.assertEqual(recent_cut([old]), "u855")

    def test_the_title_and_the_head_must_agree(self):
        for pull in [
            {"url": "a", "title": "release: cut 0.1.3", "headRefName": "backport/1-to-0.1"},
            {"url": "b", "title": "release: cut 0.1.3", "headRefName": "cut/0.1.2"},
            {"url": "c", "title": "Release: cut 0.1.3", "headRefName": "cut/0.1.3"},
            {"url": "d", "title": "release: cut 0.1.3 (#5)", "headRefName": "cut/0.1.3"},
            {"url": "e", "title": None, "headRefName": "main"},
        ]:
            with self.subTest(pull=pull):
                self.assertEqual(recent_cut([pull]), "")


class Cli(unittest.TestCase):
    def run_main(self, argv, stdin):
        import sys

        out, err = io.StringIO(), io.StringIO()
        old = sys.stdin
        sys.stdin = io.StringIO(stdin)
        try:
            with redirect_stdout(out), redirect_stderr(err):
                code = main(argv)
        finally:
            sys.stdin = old
        return code, out.getvalue(), err.getvalue()

    def test_cut_prints_output_lines(self):
        code, out, _ = self.run_main(["cut"], "\n".join(ALPHAS) + "\n")
        self.assertEqual(code, 0)
        self.assertEqual(out, "version=0.1.0\nbranch=release/0.1\nbase=v0.1.0-alpha.12\n")

    def test_ref_failure_prints_its_lines(self):
        argv = ["ref-failure", "--repo", "owner/repo", "--failed", "token",
                "--ref", "refs/heads/release/0.2", "--sha", COMMIT]
        code, out, _ = self.run_main(argv, "v0.1.0\n")
        self.assertEqual(code, 0)
        expected = ref_failure("owner/repo", "token", "refs/heads/release/0.2", COMMIT)
        self.assertEqual(out, "\n".join(expected) + "\n")

    def test_recent_cut_reads_the_json_of_gh(self):
        import json

        backport, real = RecentCut.BACKPORT, RecentCut.CUT
        self.assertEqual(self.run_main(["recent-cut"], json.dumps([backport])), (0, "\n", ""))
        both = self.run_main(["recent-cut"], json.dumps([backport, real]))
        self.assertEqual(both, (0, real["url"] + "\n", ""))
        code, out, err = self.run_main(["recent-cut"], "not json")
        self.assertEqual((code, out), (1, ""))
        self.assertEqual(err.count("\n"), 1)

    def test_an_error_is_one_line_and_exit_1(self):
        code, out, err = self.run_main(["nightly", "--date", "20261209"], "")
        self.assertEqual((code, out), (1, ""))
        self.assertEqual(err.count("\n"), 1)


if __name__ == "__main__":
    unittest.main()
