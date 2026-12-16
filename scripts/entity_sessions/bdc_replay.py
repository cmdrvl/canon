"""Offline bd-qwpd.1 baseline. Run from the repository root with Python 3.10+.

python3 scripts/entity_sessions/bdc_replay.py cohort-v1.json NEW_DIRECTORY
The external cohort contains the selection SQL, cited judgments and family split.
Only the observation projection enters Canon. No labels or issuer IDs are supplied.
The borrower profile consumes primary issuer rows, without source-alias enrichment.
Seeded runs simulate incumbent availability, never identity truth.
"""
import argparse
import hashlib
import json
import subprocess
import time
from collections import Counter
from itertools import combinations
from pathlib import Path

COHORT = "6cfe34634fc5be1907fa25143cc37377df4fb4fd76fb866b2b2d48e9c2e60e3c"
BORROWER = "078973993b3244d6d395eede3d06854c51b1797a02f82f641ef5490f01cf71e0"
SPLITS = ("development", "holdout")
RULES = "05af19c0cebf485ed691b50dfdeac216898e1bcfc300ec13910d3f6c5a06649e"
STRATEGY = "63da28a005ccc119e8435dad081f2b4a3e714c94a3e622d0f66f504abad3445e"


def digest(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for chunk in iter(lambda: f.read(1048576), b""):
            h.update(chunk)
        return h.hexdigest()


def save(path, obj):
    path.write_text(json.dumps(obj, sort_keys=True, indent=2) + "\n", encoding="utf8")


def pair(a, b):
    return tuple(sorted((a, b)))


def validate(data):
    rows, splits, names, sources = {}, {}, set(), set()
    for r in data["records"]:
        key = r["accession"], r["row"]
        if key in sources or r["id"] in rows or r["name"] in names:
            raise ValueError("duplicate observation or raw spelling")
        if r["split"] not in SPLITS or splits.setdefault(r["family"], r["split"]) != r["split"]:
            raise ValueError("family leakage")
        sources.add(key)
        names.add(r["name"])
        rows[r["id"]] = r
    seen = set()
    for a, b, truth, ref in data["labels"]:
        if a == b or pair(a, b) in seen or rows[a]["family"] != rows[b]["family"]:
            raise ValueError("invalid, repeated or cross-family pair")
        if truth not in ("same", "distinct", "unknown"):
            raise ValueError("invalid judgment")
        if truth != "unknown" and not data["cited"].get(ref):
            raise ValueError("missing evidence")
        seen.add(pair(a, b))
    return rows


def observe(r, date):
    return dict(obs_id=str(r["id"]), entity_type="organisation", surface=r["name"],
                source=dict(channel="file", file=r["accession"], row_id=r["row"]),
                attrs=dict(subject_grain="issuer", portfolio_company=r["name"],
                           candidate_surface=r["name"], candidate_surface_kind="source_primary",
                           doc_id=r["accession"], as_of_date=date))


def lines(path):
    return [json.loads(line) for line in path.read_text(encoding="utf8").splitlines()]


def grouped_pairs(groups, ids):
    # Grade final components, including pairs with no direct edge.
    return {pair(a, b) for group in groups for a, b in combinations(
        sorted({ids[name] for name in group if name in ids}), 2)}


def candidates(work, ids):
    stages = work / "stages"
    surfaces = {}
    for s in lines(stages / "prepare/surfaces.jsonl"):
        surfaces[s["surface_id"]] = set(s["raw_variants"]) & ids.keys()
    block = stages / "block"
    groups = list(surfaces.values())
    for bucket in lines(block / "exact_buckets.jsonl"):
        members = bucket["membership"]
        if members["surface_ranges"]:
            raise ValueError("compressed bucket requires range decoding")
        groups.append(set().union(*(surfaces[k] for k in members["surface_ids"])))
    exact = grouped_pairs(groups, ids)
    edges = []
    for c in lines(block / "candidates.jsonl"):
        edges.append(surfaces[c["left_surface_id"]] | surfaces[c["right_surface_id"]])
    return exact | grouped_pairs(edges, ids)


def grade(labels, retrieved, scored, solved, registered, queue, budget, vetoes=()):
    details = []
    for a, b, truth, ref in labels:
        p = pair(a, b)
        if p in registered:
            outcome = "registered"
        elif p in solved:
            outcome = "solved_without_registration"
        elif p in vetoes:
            outcome = "distinct_evidence"
        elif p in queue:
            outcome = "review"
        elif p in scored:
            outcome = "unresolved_after_support"
        elif p in retrieved:
            outcome = "no_direct_support"
        else:
            outcome = "not_retrieved"
        details.append(dict(pair=p, truth=truth, citation=ref, outcome=outcome,
                            distinct_evidence=p in vetoes, retrieved=p in retrieved,
                            scored=p in scored, solved=p in solved, registered=p in registered,
                            queued_within_budget=p in queue[:budget]))
    totals = Counter(d["truth"] for d in details)
    result = dict(denominators=dict(totals), pairs=details)
    for stage in ("retrieved", "scored", "queued_within_budget", "solved", "registered"):
        counts = Counter(d["truth"] for d in details if d[stage])
        tp, fp = counts["same"], counts["distinct"]
        result[stage] = dict(tp=tp, fp=fp, unknown=counts["unknown"],
                             recall=tp / totals["same"] if totals["same"] else None,
                             precision=tp / (tp + fp) if tp + fp else None)
    result["false_co_clusters"] = result["solved"]["fp"]
    result["unlinked_positives"] = totals["same"] - result["solved"]["tp"]
    result["review_abstentions"] = sum(tuple(d["pair"]) in queue and not d["solved"]
                                       for d in details)
    return result


def replay(binary, profile, data, rows, root, seeded):
    root.mkdir()
    session, reg, rules = root / "session", root / "registry", root / "rules.yaml"
    started = time.monotonic()

    def run(tag, *args):
        p = subprocess.run([binary, *args], cwd=root, text=True, capture_output=True)
        (root / (tag + ".stdout")).write_text(p.stdout, encoding="utf8")
        if p.returncode:
            raise RuntimeError(f"{tag}: {p.stderr} {p.stdout[:900]}")
        return json.loads(p.stdout) if p.stdout else {}

    run("init", "session", "init", "--goal", "organization replay", "--registry", reg,
        "--work-dir", session, "--registry-id", "baseline", "--prefix", "ORG", "--zero-pad", "4")
    if seeded:
        for key in data["incumbents"]:
            run(f"seed-{key}", "registry", "mint", "--registry", reg, "--canonical-type",
                "organisation", "--with-alias", f"aliases.json={rows[key]['name']}:BASELINE")
    obs = root / "observations.jsonl"
    obs.write_text("".join(json.dumps(observe(r, data["as_of"])) + "\n"
                           for r in rows.values()), encoding="utf8")
    ingest = run("ingest", "session", "ingest", session, obs)
    if ingest["accepted"] != len(rows):
        raise ValueError(ingest["rejected"])
    run("rules", "session", "rules", "init", "--out", rules)
    if digest(rules) != RULES:
        raise ValueError("session rules drift")
    # The downstream profile doesn't declare origin. Incumbents remain visible to solve.
    flags = ["--profile", profile, "--no-registry-candidates"] if profile else []
    derived = run("derive", "session", "derive", session, *flags)
    if digest(session / "derive-defaults/strategy.yaml") != STRATEGY:
        raise ValueError("derive strategy drift")
    if derived["rejected_assertions"] or derived["rejected_observations"]:
        raise ValueError("derive rejected input")
    solution = run("solve", "session", "solve", session, "--rules", rules)
    commit = run("commit", "session", "commit", session, "--bump", "patch")
    elapsed = time.monotonic() - started
    ids = {r["name"]: k for k, r in rows.items()}
    work = session / "derive-work"
    blocked = candidates(work, ids)
    scored, vetoes = set(), set()
    obs_ids = {str(k): k for k in rows}
    for e in lines(work / "assertions.jsonl"):
        if e.get("left") not in obs_ids or e.get("right") not in obs_ids:
            continue
        p = pair(obs_ids[e["left"]], obs_ids[e["right"]])
        if e["type"] in ("name_equivalent", "name_similar", "asserted_alias"):
            scored.add(p)
        elif e["type"] == "distinct":
            vetoes.add(p)
    # Structure can discover explicit aliases outside block. Exact buckets
    # retrieve all members but may emit only a star of direct assertions.
    retrieved = blocked | scored | vetoes
    solved = grouped_pairs([c["surfaces"] for c in solution["clusters"]
                            if c["outcome"] in ("accepted", "resolved_existing")], ids)
    aliases = {}
    for entry in json.loads((reg / "aliases.json").read_text()):
        aliases.setdefault(entry["canonical_id"], []).append(entry["input"])
    registered = grouped_pairs(aliases.values(), ids)
    queue = list(dict.fromkeys(pair(ids[e["left_surface"]], ids[e["right_surface"]])
                               for e in solution["review"]
                               if e["left_surface"] in ids and e["right_surface"] in ids))
    result = dict(profile=derived["profile_hash"], rules=digest(rules), inputs=digest(obs),
                  strategy=digest(session / "derive-defaults/strategy.yaml"),
                  names=len(ids), candidates=len(retrieved), candidates_per_name=2*len(retrieved)/len(ids),
                  block_pairs=sorted(blocked), positive_assertions_outside_block=sorted(scored-blocked),
                  review_pairs=len(queue), review_budget=data["review_budget"],
                  solve=solution["summary"], commit=commit["outcome"],
                  retrieved=sorted(retrieved), scored=sorted(scored), solved=sorted(solved),
                  registered=sorted(registered), distinct=sorted(vetoes), review_queue=queue)
    for split in SPLITS:
        labels = [x for x in data["labels"] if rows[x[0]]["split"] == split]
        result[split] = grade(labels, retrieved, scored, solved, registered, queue,
                              data["review_budget"], vetoes)
    save(root / "metrics.json", result)
    return result, elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cohort", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/debug/canon"))
    parser.add_argument("--profile", type=Path,
                        default=Path("../cmdrvl-soi/canon/entity/profiles/bdc_borrower.yaml"))
    args = parser.parse_args()
    if digest(args.cohort) != COHORT or digest(args.profile) != BORROWER:
        raise ValueError("frozen cohort or downstream profile changed")
    data = json.loads(args.cohort.read_text(encoding="utf8"))
    rows = validate(data)
    root = args.out.resolve()
    root.mkdir()
    summary = dict(cohort=COHORT, borrower=BORROWER, binary=digest(args.binary))
    timings = {}
    for lane, profile in (("default", None), ("borrower", args.profile.resolve())):
        for seeded in (False, True):
            key = lane + ("-incumbent" if seeded else "-cold")
            summary[key], timings[key] = replay(args.binary.resolve(), profile, data, rows,
                                               root / key, seeded)
    save(root / "baseline.json", summary)
    save(root / "seconds.json", timings)


if __name__ == "__main__":
    main()
