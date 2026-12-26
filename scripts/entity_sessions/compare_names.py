"""Compare lexical retrieval on an external, independently labeled pair set.

The input is JSON with names keyed by opaque ID and labels [id,id,judgment].
Only the names enter the matcher. The pair cap applies to each arm before the
review cap. Report raw retrieval separately from the bounded review queue.
"""
import argparse
import hashlib
import json
import subprocess
from difflib import SequenceMatcher
from itertools import combinations
from pathlib import Path

from investigation_replay import pair, rows, write


def evaluate(pairs, labels, cap, reviews):
    positives = {pair(a, b) for a, b, label in labels if label == "same"}
    negatives = {pair(a, b) for a, b, label in labels if label in ("related", "distinct")}
    offered = list(dict.fromkeys(pairs))
    retrieved = set(offered[:cap])
    queue = set(offered[:reviews])
    return dict(available=len(offered), retrieved=len(retrieved), positives=len(positives),
                reached=len(retrieved & positives), reviewed=len(queue & positives),
                false_suggestions=len(queue & negatives), unknown=len(queue - positives - negatives),
                missed=sorted(positives - retrieved), displaced=sorted((set(offered) & positives) - retrieved))


def baseline(names):
    # Standard library comparison for the offline evaluation only.
    def score(ids):
        a, b = (names[key].casefold() for key in ids)
        return SequenceMatcher(None, a, b, autojunk=False).ratio()
    return sorted(combinations(sorted(names), 2), key=lambda ids: (-score(ids), ids))


def run(binary, root, names, profile):
    root.mkdir()
    session = root / "session"

    def call(*args):
        result = subprocess.run([binary, *args], cwd=root, capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(f"{args[:2]} refused: {result.stdout[:600]} {result.stderr[:200]}")
        return json.loads(result.stdout)

    call("session", "init", "--goal", "name comparison", "--registry", root / "registry",
         "--registry-id", "comparison", "--prefix", "ID", "--zero-pad", "6", "--work-dir", session)
    records = [dict(obs_id=key, surface=name, entity_type="organisation",
                    source=dict(channel="file", id=key, lineage=key)) for key, name in sorted(names.items())]
    call("session", "ingest", session, rows(root / "observations.jsonl", records))
    flags = []
    if profile:
        path = root / "profile.yaml"
        path.write_text(profile, encoding="utf8")
        flags = ["--profile", path, "--no-registry-candidates"]
    derived = call("session", "derive", session, *flags)
    rules = root / "rules.yaml"
    call("session", "rules", "init", "--out", rules)
    solve = call("session", "solve", session, "--rules", rules)
    if solve["summary"]["accepted_tier_a"] or solve["summary"]["accepted_tier_b"]:
        raise ValueError("name-only arm asserted identity")
    frontier = call("session", "frontier", session, "--include-candidates")["discovery"]
    return [pair(*entry["endpoints"]) for entry in frontier["candidates"]], dict(
        profile_hash=derived["profile_hash"], omitted=frontier["omitted_pairs"],
        eligible_pairs=frontier["eligible_pairs"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cohort", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--cap", type=int, default=20)
    parser.add_argument("--reviews", type=int, default=10)
    args = parser.parse_args()
    if not 0 < args.reviews <= args.cap <= 100:
        raise ValueError("invalid caps")
    data = json.loads(args.cohort.read_text())
    names, labels = data["names"], data["labels"]
    if len(set(names.values())) != len(names) or any(a not in names or b not in names for a,b,_ in labels):
        raise ValueError("ambiguous input")
    root = args.out.resolve()
    root.mkdir()
    profile = Path(__file__).with_name("organization_name_review.yaml").read_text()
    variants = {"default": None, "ngram": profile}
    for metric in ("levenshtein_normalized", "token_sort_ratio", "token_set_ratio"):
        variants[metric] = profile.replace("jaro_winkler", metric)
    variants["tfidf"] = profile.replace("string_similarity", "tfidf_cosine").replace("metric: jaro_winkler, ", "")
    variants["rare"] = profile.replace("op: ngram_topk", "op: rare_token_overlap").replace(
        "      candidate_cap: 10", "      candidate_cap: 10\n      max_posting_size: 20")
    results = {}
    for key, config in variants.items():
        candidates, details = run(args.binary.resolve(), root / key, names, config)
        results[key] = dict(**details, **evaluate(candidates, labels, args.cap, args.reviews))
    results["difflib"] = evaluate(baseline(names), labels, args.cap, args.reviews)
    write(root / "metrics.json", dict(cap=args.cap, reviews=args.reviews, results=results,
                                     cohort=hashlib.sha256(args.cohort.read_bytes()).hexdigest()))


if __name__ == "__main__":
    main()
