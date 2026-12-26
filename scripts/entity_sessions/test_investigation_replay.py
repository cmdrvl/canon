import unittest

from investigation_replay import grade


class Grading(unittest.TestCase):
    def test_cluster_pairs_include_indirect_false_merges(self):
        result = grade([("a", "b", "same"), ("a", "c", "distinct")], dict(a="1", b="1", c="1"))
        self.assertEqual(result["false_merges"], [("a", "c")])
        self.assertEqual(result["unknown"], [("b", "c")])
        self.assertEqual(result["precision"], 0.5)

    def test_abstentions_and_unknowns(self):
        result = grade([("a", "b", "same")], dict(a=None, b=None))
        self.assertIsNone(result["precision"])
        self.assertEqual(result["missed"], [("a", "b")])

    def test_repeated_pair_is_rejected(self):
        with self.assertRaises(ValueError):
            grade([("a", "b", "same"), ("b", "a", "distinct")], {})


if __name__ == "__main__":
    unittest.main()
