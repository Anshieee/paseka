"""Unit tests of the publish p99 rule of ci/inbox_load.py: `python3 -m unittest ci.test_inbox_load`."""

import unittest

from ci.inbox_load import PUBLISH_ROUNDS, Failure, percentile_us, publish_p99, rounds_until

BUDGET_US = 50_000


def round_of(base_us: int, slow_us: int) -> list[float]:
    """100 round trips in seconds, shuffled: 98 at ``base_us`` and its neighbours, then two at
    ``slow_us``, so the nearest-rank p99 (the 99th sorted sample) is ``slow_us``."""
    samples = [(base_us + i) / 1e6 for i in range(98)] + [slow_us / 1e6] * 2
    return samples[1::2] + samples[::2]


class PublishP99(unittest.TestCase):
    def test_each_round_reports_its_own_p99(self):
        per_round, _ = publish_p99([round_of(1_000, 40_000), round_of(1_000, 41_000)])
        self.assertEqual(per_round, [40_000, 41_000])

    def test_a_noisy_round_over_budget_beside_quiet_rounds_passes(self):
        rounds = [round_of(2_000, 51_950), round_of(2_000, 38_000), round_of(2_000, 39_500)]
        per_round, lowest = publish_p99(rounds)
        self.assertEqual(per_round, [51_950, 38_000, 39_500])
        self.assertEqual(lowest, 38_000)
        self.assertLessEqual(lowest, BUDGET_US)

    def test_every_round_over_budget_fails(self):
        rounds = [round_of(2_000, 51_950), round_of(2_000, 60_000), round_of(2_000, 50_001)]
        _, lowest = publish_p99(rounds)
        self.assertEqual(lowest, 50_001)
        self.assertGreater(lowest, BUDGET_US)

    def test_no_round_is_a_failure(self):
        with self.assertRaises(Failure):
            publish_p99([])

    def test_an_empty_round_is_a_failure(self):
        with self.assertRaises(Failure):
            publish_p99([round_of(1_000, 2_000), []])


class RoundsUntil(unittest.TestCase):
    def played(self, *slow_us: int) -> int:
        """How many rounds run when round ``i`` has the p99 ``slow_us[i]``."""
        return len(rounds_until(BUDGET_US, lambda r: (round_of(2_000, slow_us[r]), 0, 0)))

    def test_a_round_within_the_budget_is_the_last(self):
        self.assertEqual(self.played(BUDGET_US), 1)
        self.assertEqual(self.played(51_950, 38_000), 2)

    def test_over_the_budget_every_round_runs(self):
        self.assertEqual(self.played(51_950, 60_000, 50_001), PUBLISH_ROUNDS)


class Percentile(unittest.TestCase):
    def test_nearest_rank_of_unsorted_samples(self):
        samples = [i / 1e6 for i in range(100, 0, -1)]
        self.assertEqual(percentile_us(samples, 50), 50)
        self.assertEqual(percentile_us(samples, 99), 99)

    def test_a_single_sample_is_every_percentile(self):
        self.assertEqual(percentile_us([0.003], 50), 3_000)
        self.assertEqual(percentile_us([0.003], 99), 3_000)


if __name__ == "__main__":
    unittest.main()
