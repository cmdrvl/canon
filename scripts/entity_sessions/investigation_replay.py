"""Offline paired replay. Each family has a separate visible bundle and truth file.

Run with python3 scripts/entity_sessions/investigation_replay.py MANIFEST NEW_DIR
--binary /path/to/canon. The manifest freezes the SHA256 of each file, the family
denominator, and the driver budget. Answers are keyed by scoped request ID.
"""
import argparse
import hashlib
import hmac
import json
import subprocess
import time
from itertools import combinations
from pathlib import Path

ARMS = ("ordinary", "unranked", "ranked")


def load(path, expected):
    data = path.read_bytes()
    if not hmac.compare_digest(hashlib.sha256(data).hexdigest(), expected):
        raise ValueError(f"input changed: {path.name}")
    return json.loads(data)


def write(path, data):
    path.write_text(json.dumps(data, sort_keys=True), encoding="utf8")


def rows(path, records):
    path.write_text("".join(json.dumps(row) + "\n" for row in records), encoding="utf8")
    return path


def pair(a, b):
    return tuple(sorted((a, b)))


def grade(labels, decisions):
    truth = {}
    for left, right, label in labels:
        key = pair(left, right)
        if key in truth or left == right or label not in {"same", "distinct", "unknown"}:
            raise ValueError("invalid judgment")
        truth[key] = label
    accepted = {pair(a, b) for a, b in combinations(sorted(decisions), 2)
                if decisions[a] and decisions[a] == decisions[b]}
    correct = {p for p in accepted if truth.get(p) == "same"}
    wrong = {p for p in accepted if truth.get(p) == "distinct"}
    known = len(correct) + len(wrong)
    return dict(correct=sorted(correct), false_merges=sorted(wrong),
                unknown=sorted(accepted - correct - wrong),
                missed=sorted(p for p, value in truth.items() if value == "same" and p not in correct),
                precision=len(correct) / known if known else None)


def replay(binary, root, visible, budget, arm):
    root.mkdir()
    session, registry, rules = root / "session", root / "registry", root / "rules.yaml"
    rules.write_text(visible["rules"], encoding="utf8")
    started = time.monotonic()

    def run(*args, exits=(0,)):
        result = subprocess.run([binary, *args], capture_output=True, text=True, cwd=root)
        if result.returncode not in exits:
            raise RuntimeError(f"{args[:2]} returned {result.returncode}: {result.stderr}")
        return json.loads(result.stdout)

    run("session", "init", "--goal", "offline investigation", "--registry", registry,
        "--registry-id", "replay", "--prefix", "ID", "--zero-pad", "6", "--work-dir", session)
    observations = visible["observations"]
    surfaces = {o["obs_id"]: o["surface"] for o in observations}
    if len(surfaces) != len(observations) or len(set(surfaces.values())) != len(surfaces):
        raise ValueError("replay requires distinct observation IDs and surfaces")
    run("session", "ingest", session, rows(root / "observations.jsonl", observations))
    if visible.get("initial"):
        run("session", "assert", session, rows(root / "initial.jsonl", visible["initial"]))
    if visible.get("profile"):
        profile = root / "profile.yaml"
        profile.write_text(visible["profile"], encoding="utf8")
        run("session", "derive", session, "--profile", profile)
    solve_args = ["session", "solve", session, "--rules", rules]
    if visible.get("relationships"):
        profile = root / "relations.yaml"
        profile.write_text(visible["relationships"], encoding="utf8")
        solve_args.extend(["--relationship-profile", profile])
    attempts, trace = [], []
    spent = 0
    for step in range(budget["reviews"] + 1):
        solved = run(*solve_args)
        if step == budget["reviews"]:
            break
        args = ["session", "frontier", session, "--include-candidates"]
        if arm != "ordinary":
            guide = root / "guide.json"
            write(guide, dict(version="canon.session.guidance.v1", budget=budget,
                              capabilities=visible["capabilities"], attempts=attempts,
                              unranked=arm == "unranked", scenarios=visible.get("scenarios", [])))
            args.extend(["--guidance", guide])
        frontier = run(*args)
        requests = [r for item in frontier["work_items"] for r in item.get("requests", [])]
        requests.extend(r for candidate in frontier["discovery"]["candidates"] for r in candidate.get("requests", []))
        if arm == "ordinary":
            queue = [r["request_id"] for r in requests]
        else:
            guidance = frontier["guidance"]
            queue = [p["request_id"] for p in guidance["plan"]]
            if sorted(r["request_id"] for r in requests) != sorted(
                    a["request"]["request_id"] for a in guidance["ranked"]):
                raise ValueError("the guidance request set differs from the visible frontier")
        trace.append(dict(state=frontier["solve_hash"], requests=sorted(r["request_id"] for r in requests),
                          candidates=[c["endpoints"] for c in frontier["discovery"]["candidates"]]))
        tried = {a["request_id"] for a in attempts}
        choice = next((key for key in queue if key not in tried and key in visible["responses"]
                       and visible["responses"][key]["cost"] <= budget["total"] - spent), None)
        if choice is None:
            break
        response = visible["responses"][choice]
        cost = response["cost"]
        if type(cost) is not int or cost < 0:
            raise ValueError("invalid cost")
        spent += cost
        attempt = dict(id=str(step), unit=budget["unit"], request_id=choice, spent=cost,
                       capability_id=response["capability_id"], status="failed")
        if response.get("facts"):
            reply = run("session", "assert", session, rows(root / f"answer-{step}.jsonl", response["facts"]))
            if reply["rejected"]:
                raise ValueError("invalid response")
            attempt.update(status="returned", evidence_ids=response["evidence_ids"])
        attempts.append(attempt)
    run("session", "commit", session, "--bump", "patch", exits=(0, 1))
    query = rows(root / "replay.jsonl", [{"surface": v} for v in surfaces.values()])
    lookup = run(query, "--registry", registry, "--column", "surface", "--explicit", "--plain-json-values", exits=(0, 1))
    mapping = {row["input"]: row["canonical_id"] for row in lookup["mappings"]}
    decisions = {obs_id: mapping.get(surface) for obs_id, surface in surfaces.items()}
    return dict(decisions=decisions, attempts=attempts, trace=trace, spent=spent,
                remaining=budget["total"] - spent, summary=solved["summary"],
                elapsed=time.monotonic() - started)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    families = manifest["families"]
    if not families or len({f["id"] for f in families}) != len(families):
        raise ValueError("require distinct frozen families")
    base = args.manifest.resolve().parent
    root = args.out.resolve()
    root.mkdir()
    results = []
    for number, family in enumerate(families):
        visible = load(base / family["visible"], family["visible_sha256"])
        outcomes = {}
        for order, arms in enumerate((ARMS, reversed(ARMS))):
            for arm in arms:
                result = replay(args.binary.resolve(), root / f"{number}-{order}-{arm}",
                                visible, manifest["budget"], arm)
                if order and any(result[k] != outcomes[arm][k] for k in result if k != "elapsed"):
                    raise ValueError(f"replay drift: {number} {arm}")
                outcomes[arm] = result
        labels = load(base / family["truth"], family["truth_sha256"])
        for outcome in outcomes.values():
            outcome["grade"] = grade(labels, outcome.pop("decisions"))
            outcome["veto_violations"] = len(outcome["grade"]["false_merges"])
        results.append(dict(family=family["id"], domain=family["domain"], arms=outcomes))
    comparisons = {}
    for baseline in ("ordinary", "unranked"):
        gains, losses = [], []
        for family in results:
            arms = family["arms"]
            ranked = set(map(tuple, arms["ranked"]["grade"]["correct"]))
            control = set(map(tuple, arms[baseline]["grade"]["correct"]))
            gains.append(len(ranked - control))
            losses.append(len(control - ranked))
        comparisons[baseline] = dict(gains=gains, losses=losses, net=sum(gains) - sum(losses))
    write(root / "results.json", dict(families=results, denominator=len(families), comparisons=comparisons))


if __name__ == "__main__":
    main()
