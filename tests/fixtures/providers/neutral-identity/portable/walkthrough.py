"""Build a neutral frozen input and replay it with an explicitly selected Canon binary."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from blake3 import blake3


def digest(data):
    return "blake3:" + blake3(data).hexdigest()


def encode(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def produce(bundle, output, producer):
    # The seed supplies the SDK declaration and package pins. All byte counts,
    # locators and content digests come from the actual local records.
    manifest = json.loads((bundle / "input.json").read_bytes())
    provider = manifest["provider_manifest"]
    provider["provider_id"] = producer
    source = (bundle / "source.jsonl").read_bytes()
    profile = (bundle / "profile.yaml").read_bytes()
    facts = []
    for ordinal, line in enumerate(source.splitlines(), 1):
        row = json.loads(line)
        facts.append({
            "fact_key": row["record_id"],
            "fact_schema": provider["mapping"]["fact_schema"],
            "fields": {**row, "value": row["identifier_value"]},
            "source_digest": digest(source),
            "locator": {"source_path": "source.jsonl", "record_ordinal": ordinal,
                        "line_number": ordinal, "field_path": "identifier_value"},
        })
    part = b"".join(encode(fact) + b"\n" for fact in facts)
    manifest["source_manifest"]["files"] = [{
        "path": "source.jsonl", "media_type": "application/x-ndjson",
        "bytes": len(source), "content_digest": digest(source),
    }]
    manifest["profile_blake3"] = digest(profile)
    manifest["parts"] = [{"path": "facts.jsonl", "records": len(facts),
                          "bytes": len(part), "content_digest": digest(part)}]
    for name, data in [("source.jsonl", source), ("profile.yaml", profile),
                       ("filings.jsonl", (bundle / "filings.jsonl").read_bytes()),
                       ("facts.jsonl", part), ("input.json", encode(manifest) + b"\n")]:
        (output / name).write_bytes(data)


def run(binary, root):
    def canon(*args, code=0):
        result = subprocess.run([binary, *args], cwd=root, capture_output=True)
        if result.returncode != code:
            raise RuntimeError(f"{args[0]} exited {result.returncode}")
        return result.stdout

    def interpret(mode):
        return canon("registry", "search-evidence", "--source", "frozen",
                     "--input-manifest", "input.json", "--profile", "profile.yaml",
                     "--observations", "filings.jsonl", "--emit", mode)

    report = json.loads(interpret("json"))
    streams = {name: interpret(name) for name in ("observations", "evidence")}
    inputs = {"input_manifest": "input.json", "profile": "profile.yaml", "filings": "filings.jsonl"}
    bindings = {name: digest((root / path).read_bytes()) for name, path in inputs.items()}
    bindings.update({name: digest(data) for name, data in streams.items()})
    if report["bindings"] != bindings or report["version"] != "canon.provider.search_evidence.v1":
        raise ValueError("projection binding mismatch")
    for name, data in streams.items():
        if [json.loads(line) for line in data.splitlines()] != report[name]:
            raise ValueError("projection stream mismatch")
        (root / (name + ".jsonl")).write_bytes(data)
    (root / "registries.yaml").write_text("""version: canon.session.registries.v1
kinds:
  organisation:
    registry: registry
    registry_id: firms
    canonical_type: firm
    prefix: ORG
    zero_pad: 4
    alias_file: aliases.json
""")
    (root / "rules.yaml").write_text("""version: canon.entity.session.rules.v1
keys:
  id.synthetic.external: {authoritative: true, single_valued: true}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [attribute_agreement]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
""")
    canon("session", "init", "--goal", "Neutral producer", "--work-dir", "work",
          "--registries", "registries.yaml")
    for verb, path in [("ingest", "filings.jsonl"), ("ingest", "observations.jsonl"),
                       ("assert", "evidence.jsonl")]:
        receipt = json.loads(canon("session", verb, "work", path))
        if receipt["rejected"]:
            raise ValueError("session rejected evidence")
    canon("session", "solve", "work", "--rules", "rules.yaml")
    committed = json.loads(canon("session", "commit", "work", "--bump", "patch"))
    canon("session", "export", "work", "--format", "evidence-closure", "--out", "closures")
    canon("registry", "lint", "registry")
    (root / "tape.csv").write_text("name\nAlpha Research Collective\nBeta Analysis Bureau\n")
    args = ("tape.csv", "--registry", "registry", "--column", "name", "--no-witness")
    first = canon(*args, code=1)
    if first != canon(*args, code=1):
        raise ValueError("lookup drift")
    print(json.dumps({"selected": report["selected"], "withheld": report["withheld"],
                      "minted": len(committed["minted"]), "lookup": json.loads(first)["summary"]}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("--producer", default="pkg.neutral.identity_provider")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="neutral evidence ") as directory:
        root = Path(directory)
        produce(Path(__file__).resolve().parent, root, args.producer)
        run(args.binary.resolve(strict=True), root)
