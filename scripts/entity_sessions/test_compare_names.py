import unittest

from compare_names import baseline, evaluate


class Comparison(unittest.TestCase):
    def test_budget_and_omissions(self):
        pairs = [("a", "b"), ("a", "c"), ("b", "c")]
        result = evaluate(pairs, [("a", "b", "distinct"), ("b", "c", "same")], 2, 1)
        self.assertEqual(result["false_suggestions"], 1)
        self.assertEqual(result["reached"], 0)
        self.assertEqual(result["displaced"], [("b", "c")])

    def test_ties_do_not_follow_input_order(self):
        self.assertEqual(baseline(dict(z="a", y="b", x="c")), baseline(dict(x="c", y="b", z="a")))


if __name__ == "__main__":
    unittest.main()
