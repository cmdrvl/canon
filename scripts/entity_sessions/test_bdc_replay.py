"""Run with python3 -B -m unittest discover -s scripts/entity_sessions."""
import unittest

from bdc_replay import grade, grouped_pairs, observe, validate


class ReplayTests(unittest.TestCase):
    def setUp(self):
        self.rows = [
            dict(id=i, name=name, family="one", split="development",
                 accession="filing", row=str(i)) for i, name in enumerate(("A", "B", "C"))
        ]
        self.data = dict(records=self.rows, labels=[[0, 1, "same", "citation"]],
                         cited={"citation": ["evidence"]})

    def test_family_leakage_and_repeated_positions(self):
        self.assertEqual(len(validate(self.data)), 3)
        self.rows[1]["split"] = "holdout"
        with self.assertRaisesRegex(ValueError, "leakage"):
            validate(self.data)
        self.rows[1].update(split="development", name="A")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            validate(self.data)

    def test_labels_never_reach_solver(self):
        self.assertEqual(observe(self.rows[0], "2026-09-30"),
                         observe(dict(self.rows[0], family="other", split="holdout"),
                                 "2026-09-30"))
        self.data["cited"] = {}
        with self.assertRaisesRegex(ValueError, "missing evidence"):
            validate(self.data)

    def test_missed_pair_stays_in_denominator(self):
        labels = [(0, 1, "same", "a"), (1, 2, "same", "b"), (0, 2, "unknown", None)]
        report = grade(labels, {(0, 1), (0, 2)}, set(), set(), set(), [(0, 2), (0, 1)], 1)
        self.assertEqual(report["retrieved"]["recall"], 0.5)
        self.assertEqual(report["retrieved"]["precision"], 1)
        self.assertEqual(report["queued_within_budget"]["tp"], 0)
        self.assertIsNone(report["solved"]["precision"])
        self.assertEqual(report["unlinked_positives"], 2)

    def test_indirect_wrong_merge_and_failed_attachment(self):
        component = grouped_pairs([["A", "B", "C"]], {"A": 0, "B": 1, "C": 2})
        edges = {(0, 1), (1, 2)}
        report = grade([(0, 2, "distinct", "a"), (0, 1, "same", "b")],
                       edges, edges, component, set(), [], 10)
        self.assertEqual(report["false_co_clusters"], 1)
        self.assertEqual(report["solved"]["precision"], 0.5)
        self.assertEqual(report["registered"]["tp"], 0)
        self.assertFalse(report["pairs"][0]["scored"])

    def test_loss_reasons_distinguish_retrieval_support_and_commit(self):
        labels = [(0, 1, "same", "a"), (0, 2, "same", "b"),
                  (1, 2, "unknown", None), (2, 3, "distinct", "c"),
                  (3, 4, "same", "d"), (4, 5, "same", "e")]
        report = grade(labels, {(0, 2), (1, 2), (2, 3), (3, 4), (4, 5)},
                       {(1, 2), (3, 4), (4, 5)}, {(3, 4), (4, 5)}, {(4, 5)},
                       [(1, 2)], 1, {(2, 3)})
        self.assertEqual([p["outcome"] for p in report["pairs"]],
                         ["not_retrieved", "no_direct_support", "review",
                          "distinct_evidence", "solved_without_registration", "registered"])
