"""Run with python3 -B -m unittest discover -s scripts/entity_sessions."""
import json
import tempfile
import unittest
from pathlib import Path

from review_candidates import diverse_order, location_signals, pending_pairs


class ReviewCandidatesTests(unittest.TestCase):
    def test_cycles_across_name_families_before_repeating_one(self):
        rows = [
            dict(left="a", right="b", score_units=9999),
            dict(left="a", right="c", score_units=9998),
            dict(left="x", right="y", score_units=9800),
            dict(left="m", right="n", score_units=9700),
        ]
        order = [(item["left"], item["right"]) for item in diverse_order(rows)]
        self.assertEqual(order, [("a", "b"), ("x", "y"), ("m", "n"), ("a", "c")])
        self.assertEqual(order, [(item["left"], item["right"])
                                 for item in diverse_order(list(reversed(rows)))])

    def test_direct_distinct_and_related_pairs_are_excluded(self):
        with tempfile.TemporaryDirectory() as directory:
            session = Path(directory)
            work = session / "derive-work"
            work.mkdir()
            assertions = [
                dict(type="name_similar", left="a", right="b",
                     basis={"explanation": "jaro score_units=9800"}),
                dict(type="name_similar", left="a", right="c",
                     basis={"explanation": "jaro score_units=9600"}),
                dict(type="name_similar", left="a", right="d",
                     basis={"explanation": "jaro score_units=9500"}),
                dict(type="distinct", left="a", right="c"),
                dict(type="related", left="a", right="d"),
            ]
            (work / "assertions.jsonl").write_text(
                "".join(json.dumps(item) + "\n" for item in assertions))
            rows = {key: {"obs_id": key, "surface": key} for key in ("a", "b", "c", "d")}
            result = pending_pairs(session, {"work_items": []}, rows)
            self.assertEqual([(item["left"], item["right"]) for item in result],
                             [("a", "b")])

    def test_solver_review_precedes_unresolved_similarity(self):
        rows = [dict(left="a", right="b", score_units=9900),
                dict(left="x", right="y", score_units=None, frontier={"id": "f"})]
        self.assertEqual([(item["left"], item["right"]) for item in diverse_order(rows)],
                         [("x", "y"), ("a", "b")])

    def test_location_orders_review_without_vetoing_different_states(self):
        rows = [
            dict(left="a", right="b", score_units=10000,
                 rank_signals=location_signals(
                     dict(state="NY", zip5="10001"), dict(state="CA", zip5="94105"))),
            dict(left="x", right="y", score_units=8500,
                 rank_signals=location_signals(
                     dict(address="10 Main St", city="Reno", state="NV", zip5="89501"),
                     dict(address="10 MAIN ST", city="RENO", state="nv", zip5="89501"))),
        ]
        self.assertEqual([(item["left"], item["right"]) for item in diverse_order(rows)],
                         [("x", "y"), ("a", "b")])
        self.assertTrue(rows[0]["rank_signals"]["different_state"])
        self.assertEqual(len(list(diverse_order(rows))), 2)

    def test_missing_location_does_not_count_as_agreement(self):
        self.assertEqual(location_signals(dict(zip5="", address=None, state=""),
                                          dict(zip5="", address="", state="")),
                         dict(same_zip5=False, same_address=False,
                              same_city_state=False, different_state=False))
        rows = [dict(left="a", right="b", score_units=9700),
                dict(left="x", right="y", score_units=9600)]
        self.assertEqual([(item["left"], item["right"]) for item in diverse_order(rows)],
                         [("a", "b"), ("x", "y")])

    def test_frontier_uses_observation_ids_and_preserves_measured_score(self):
        with tempfile.TemporaryDirectory() as directory:
            session = Path(directory)
            work = session / "derive-work"
            work.mkdir()
            (work / "assertions.jsonl").write_text(json.dumps(dict(
                type="name_similar", left="a", right="b",
                basis={"explanation": "jaro score_units=9400"})) + "\n")
            rows = {key: {"obs_id": key, "surface": "Shared" if key == "c" else key}
                    for key in ("a", "b", "c")}
            frontier = {"work_items": [dict(
                frontier_id="f1", observations=[{"obs_id": "a"}, {"obs_id": "b"}],
                observations_truncated=False, cannot_link_vetoes=[],
                missing="needs_human", existing_partial_evidence=[]),
                dict(frontier_id="f2", observations=[{"obs_id": "b"}, {"obs_id": "c"}],
                     observations_truncated=False, cannot_link_vetoes=[], missing="needs_human",
                     existing_partial_evidence=[])]}
            result = pending_pairs(session, frontier, rows)
            self.assertEqual([(item["left"], item["right"], item["score_units"])
                              for item in result], [("a", "b", 9400), ("b", "c", None)])
            self.assertEqual([item["frontier"]["id"] for item in result], ["f1", "f2"])


if __name__ == "__main__":
    unittest.main()
