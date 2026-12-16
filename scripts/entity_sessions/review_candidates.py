#!/usr/bin/env python3
"""Show a bounded, diverse set of unresolved session name comparisons.

Run after `canon session derive` and `canon session solve`:
  python3 scripts/entity_sessions/review_candidates.py SESSION --limit 10

The output is a worklist. It never asserts identity or changes a registry.
"""

import argparse
import csv
import json
import re
import subprocess
from collections import defaultdict
from pathlib import Path

SCORE = re.compile(r"\bscore_units=(\d+)\b")


def canon_json(binary, *args):
    result = subprocess.run([str(binary), *map(str, args)], capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"canon {' '.join(map(str, args))}: {result.stderr}{result.stdout}")
    return json.loads(result.stdout)


def pair(left, right):
    return tuple(sorted((left, right)))


def read_rows(session):
    with (session / "derive-work/rows.csv").open(newline="", encoding="utf8") as stream:
        rows = list(csv.DictReader(stream))
    return {row["obs_id"]: row for row in rows}


def pending_pairs(session, frontier, rows):
    pending = {}
    vetoes = set()
    with (session / "derive-work/assertions.jsonl").open(encoding="utf8") as stream:
        for line in stream:
            item = json.loads(line)
            left, right = item.get("left"), item.get("right")
            if left not in rows or right not in rows or left == right:
                continue
            key = pair(left, right)
            if item["type"] in ("distinct", "related"):
                vetoes.add(key)
            if item["type"] != "name_similar":
                continue
            basis = item.get("basis", {})
            match = SCORE.search(basis.get("explanation", ""))
            if match is None:
                continue
            candidate = dict(left=key[0], right=key[1],
                             score_units=int(match.group(1)), basis=basis)
            if key not in pending or candidate["score_units"] > pending[key]["score_units"]:
                pending[key] = candidate
    for work in frontier["work_items"]:
        if (len(work["observations"]) != 2 or work["observations_truncated"]
                or work["cannot_link_vetoes"]):
            continue
        left, right = (observation["obs_id"] for observation in work["observations"])
        if left not in rows or right not in rows or left == right:
            continue
        key = pair(left, right)
        candidate = pending.setdefault(key, dict(left=key[0], right=key[1],
                                                 score_units=None, basis=None))
        candidate["frontier"] = dict(id=work["frontier_id"], missing=work["missing"],
                                     existing_partial_evidence=work["existing_partial_evidence"])
    return [item for key, item in pending.items() if key not in vetoes]


def rank(item):
    signals = item.get("rank_signals", {})
    return (-int("frontier" in item),
            -int(signals.get("same_zip5", False)),
            -int(signals.get("same_address", False)),
            -int(signals.get("same_city_state", False)),
            int(signals.get("different_state", False)),
            -(item["score_units"] or 0),
            item["left"], item["right"])


def location_signals(left, right):
    """Optional review-order signals, never evidence or an identity veto."""
    def value(row, field):
        return (row.get(field) or "").strip().casefold()

    def same(field):
        a, b = value(left, field), value(right, field)
        return bool(a and b and a == b)

    state_a, state_b = value(left, "state"), value(right, "state")
    return dict(same_zip5=same("zip5"), same_address=same("address"),
                same_city_state=same("city") and same("state"),
                different_state=bool(state_a and state_b and state_a != state_b))


def diverse_order(candidates):
    """Cycle through connected name families, highest score first within each."""
    parent = {}

    def root(node):
        parent.setdefault(node, node)
        while parent[node] != node:
            parent[node] = parent[parent[node]]
            node = parent[node]
        return node

    for item in candidates:
        left, right = root(item["left"]), root(item["right"])
        parent[max(left, right)] = min(left, right)
    groups = defaultdict(list)
    for item in candidates:
        groups[root(item["left"])].append(item)
    for group in groups.values():
        group.sort(key=rank)
    ordered_groups = sorted(groups.values(), key=lambda group: rank(group[0]))
    for index in range(max(map(len, ordered_groups), default=0)):
        for group in ordered_groups:
            if index < len(group):
                yield group[index]


def worklist(session, binary, limit):
    frontier = canon_json(binary, "session", "frontier", session, "--emit", "json")
    rows = read_rows(session)
    candidates = pending_pairs(session, frontier, rows)
    for item in candidates:
        item["rank_signals"] = location_signals(rows[item["left"]], rows[item["right"]])
    explanation = {}

    def explain(obs_id):
        if obs_id not in explanation:
            explanation[obs_id] = canon_json(binary, "session", "explain",
                                             session, obs_id, "--emit", "json")
        return explanation[obs_id]

    selected = []
    for item in diverse_order(candidates):
        left, right = item["left"], item["right"]
        a, b = explain(left), explain(right)
        first, second = a["cluster"], b["cluster"]
        if first["id"] == second["id"] and first["outcome"] in ("accepted", "resolved_existing"):
            continue
        if first["outcome"] == "contradiction" or second["outcome"] == "contradiction":
            continue
        if any(edge["other_surface"] == rows[right]["surface"]
               and any(evidence["type"] in ("distinct", "related")
                       for evidence in edge["evidence"]) for edge in a["edges"]):
            continue
        selected.append(dict(
            left=dict(obs_id=left, surface=rows[left]["surface"],
                      source_row_id=rows[left]["source_row_id"],
                      source=rows[left].get("doc_id", "")),
            right=dict(obs_id=right, surface=rows[right]["surface"],
                       source_row_id=rows[right]["source_row_id"],
                       source=rows[right].get("doc_id", "")),
            score_units=item["score_units"], basis=item["basis"],
            rank_signals=item["rank_signals"],
            frontier=item.get("frontier"),
        ))
        if len(selected) == limit:
            break
    return dict(version="canon.session.review_candidates.v1", limit=limit,
                considered=len(candidates), selected=selected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/canon"))
    parser.add_argument("--limit", type=int, default=10)
    args = parser.parse_args()
    if args.limit < 1:
        parser.error("--limit must be positive")
    print(json.dumps(worklist(args.session.resolve(), args.binary.resolve(), args.limit),
                     sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
