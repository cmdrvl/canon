# canon — Canonical Lookup and Registry Substrate

> Current core substrate specification. This document defines exact runtime
> lookup, registry files, refusal semantics, exports, packages, and shared
> invariants. Evidence workbenches under `canon entity`, including link mode,
> compile uncertain observations into reviewed registry updates before normal
> lookup runs.

## One-line promise
**Compile accepted identity knowledge into versioned registries, then replay it exactly. Know what matched, what did not, and why.**

If runtime lookup cannot resolve, say so clearly. If evidence is uncertain, keep
it in a workbench artifact, review queue/inbox, or explicit refusal; never smuggle it
into accepted runtime matches.

---

## Problem (clearly understood)
Structured data is full of identifier chaos:
- the same entity has 5 names across 3 vendors
- external IDs map to internal IDs, but the mapping version matters
- record, organization, fund, property, person, or asset labels drift across source systems
- reviewed aliases and refused ambiguities need to replay the same way next month

Today this means:
- ad-hoc VLOOKUP chains
- unmaintained Python scripts with hardcoded aliases
- "just ask Dave, he knows the mappings"
- zero reproducibility — the same input resolves differently next month

`canon` replaces that with a deterministic registry substrate and a clear
compiler boundary:

```text
messy evidence -> deterministic artifacts -> audit/review -> versioned registry -> exact replay
```

The default `canon <INPUT> --registry ... --column ...` command is the replay
step. It does not run open-ended evidence collection, provider lookup, ontology
reasoning, clustering, or probabilistic matching.

Architecture note: this plan defines the core lookup kernel and registry
substrate. Domain-specific resolution workbenches, such as `canon entity`, may
create audited registry updates, but normal `canon` lookup remains exact
registry lookup. See `docs/IDENTITY_ARCHITECTURE.md` for the boundary. Canon Geo
is governed by `docs/PLAN_CANON_GEO.md`; its source-generic agent operating model
is `docs/CANON_GEO_AGENT_ARCHITECTURE.md`. Neither changes the exact replay path.

---

## Non-goals (explicit)
The core `canon` lookup path is NOT:
- a fuzzy matcher (suggestions may be probabilistic, but accepted mappings are deterministic)
- a master data management system
- a generic record linker at lookup time
- an address parser or geocoder
- a data cleansing tool
- a replacement for a proper MDM platform at scale
- an industry ontology, provider-knowledge bundle, or domain dictionary

It does not call remote providers at resolution time.
Registry materialization is an explicit maintenance workflow; normal `canon` runs still resolve input values against local versioned registries and record everything.

These non-goals do not prohibit bounded resolution workbenches. They prohibit
mixing fuzzy or multi-column matching into the production lookup kernel.
Workbench commands must emit inspectable artifacts, abstain on ambiguity, pass
audit gates before promotion, and write durable knowledge back into versioned
registries.

Industry expertise, provider semantics, domain thresholds, and adapter-specific
field mappings belong in registries, profiles, strategies, packages, or
out-of-tree extensions. They are not core defaults.

---

## CLI (v0)
```bash
canon <INPUT> --registry <REGISTRY> --column <COLUMN> [--scope DIMENSION=VALUE]... [--emit json|csv | --json] [--canon-column <NAME>] [--map-out <PATH>] [--inbox-out <FILE> --inbox-project <P> --inbox-run <R> --inbox-seen-at <RFC3339> [--inbox-raw-ref]] [--max-rows <N>] [--max-bytes <N>]
canon doctor [--json]
canon doctor capabilities [--json]
canon doctor triage [--json]
canon doctor robot-docs
canon capabilities [--json [--all]]
canon robot-docs guide
canon doctor health [--json]          # deprecated alias of `canon doctor [--json]`
canon doctor --robot-triage           # deprecated alias of `canon doctor triage --json`
canon --robot-triage                  # deprecated alias of `canon doctor triage --json`
canon temporal compile --request <REQUEST.json> [--emit json|summary] [--max-bytes <N>] [--no-witness]
canon temporal relation finalize --facts <FACTS.json> [--emit json|summary] [--max-bytes <N>] [--no-witness]
canon package pack --root <DIR> --package <package.json> --out <ARCHIVE>
canon package inspect <ARCHIVE> [--emit json|summary]
canon package verify <ARCHIVE> [--emit json|summary]
canon package unpack <ARCHIVE> --target <EMPTY_DIR> [--emit json|summary]
canon package push --archive <ARCHIVE> --registry <OCI_BASE_URL> --repository <REPOSITORY> [--tag <TAG>] [--emit json|summary]
canon package pull --registry <OCI_BASE_URL> --repository <REPOSITORY> --cache <DIR> (--digest <sha256:...>|--tag <TAG>) [--emit json|summary]
canon project init <DIR> [--project-id <ID>] [--mapping-profile <REF>] [--emit json|summary]
canon project validate <DIR> [--manifest <PATH>] [--emit json|summary]
canon project describe <DIR> [--manifest <PATH>] [--emit json|summary]
canon project lock refresh --manifest <MANIFEST> --out <LOCK> [--emit json|summary]
canon project plan --manifest <MANIFEST> --lock <LOCK> [--out <PLAN>] [--cache-hit <NODE>...] [--emit json|summary]
canon project run [--plan <PLAN>] [--manifest <MANIFEST>] [--lock <LOCK>] [--node <NODE>...] [--workspace <DIR>] [--work-dir <DIR>] [--max-parallelism <N>] [--allow-network] [--allow-mutation-gates] [--emit json|summary]
# Geo primary surface
canon geo capabilities [--guide] [--emit json]
canon geo plan --question <QUESTION.json> --capabilities <CAPABILITIES.json> --inventory <INVENTORY.json> --profile <PROFILE.json> --budget <BUDGET.json>
canon geo run --plan <PLAN.json> --work-dir <DIR> [--input <NODE_ID:BINDING_ID=PATH>...] [--satisfy <REQUEST_ID=RECEIPT.json>...]
canon geo replan-from-acquisition --base-plan <PLAN.json> --base-inventory <INVENTORY.json> --question <QUESTION.json> --capabilities <CAPABILITIES.json> --profile <PROFILE.json> --budget <BUDGET.json> --satisfy <REQUEST_ID=RECEIPT.json> --local-artifact <LOCAL_ARTIFACT_ID=PATH>... [--result <DIGEST_ID=PATH>...] --advancement-out <ADVANCEMENT.json>
canon geo inspect --run <DIR> [--component <ID>] [--compare <OTHER_RUN>] [--recommend-next] [--emit json|summary]
canon geo ledger
canon geo ledger build --seed <SEED.json> --composition <ARTIFACT_ID=COMPOSITION.json> --evidence <ARTIFACT_ID=EVIDENCE.json>
canon geo ledger card --subject-id <SUBJECT_ID> --context <CONTEXT.json> --ortho-pin <PIN.json> [--composition <COMPOSITION.json> --evidence <EVIDENCE.json> --geometry <GEOMETRY.json>] [--explanation <EXPLANATION.json>] [--explicit]
canon geo ledger collision --ledgers <LEDGER.json> <LEDGER.json> [--pari-passu <DECLARATIONS.json>] [--adjacency <PARCEL_TO_BLOCK.json>]
canon geo ledger exposure --ledger <LEDGER.json> --advisory <ADVISORY.json> --geometry <GEOMETRY.json> --archive <ARCHIVE.json>
canon geo ledger validate --ledger <LEDGER.json>
canon geo evaluate --population <POPULATION.json> [--truth <DEED_TRUTH.json> --truth-plane deed_grain_instrument] [--artifact-dir <DIR>] [--e4-assessment-out <ASSESSMENT.json>] [--e4-before-assessment <BEFORE.json> --e4-rescore-out <COMPARISON.json>]

# Geo stage leaves (used by geo run and Demo 0)
canon geo link-sources --request <REQUEST.json> --rows-out <ROWS.csv>
canon geo materialize-home-cells --rows <ROWS.json>
canon geo tile-work --request <REQUEST.json>
canon geo reconcile-tiles --request <REQUEST.json>
canon geo solve --request <REQUEST.json>
canon geo materialize-geometry --request <REQUEST.json>
canon geo materialize-warehouse-geometry --rows <ROWS.json>
canon geo materialize-evidence --rows <ROWS.json>
canon geo materialize-address-evidence --request <REQUEST.json>
canon geo compile-evidence --request <REQUEST.json>
canon geo stack-evidence --population <POPULATION.json> --overlay <OVERLAY.json>

# Geo measurement adapters
canon geo materialize-h7-population --rows <ROWS.json>
canon geo materialize-h7-staging-batch --batch <BATCH.json>
canon geo materialize-h7-pip-block-batch --batch <BATCH.json>
canon inbox list --inbox <INBOX.json> [--policy <POLICY.json>] [--limit <N>] [--cursor <CURSOR>] [--event-kind <KIND>...] [--reason-code <REASON>...] [--field-role <ROLE>...] [--partition <KEY>...] [--emit json|summary]
canon inbox show --inbox <INBOX.json> --event-key <KEY> [--policy <POLICY.json>] [--emit json|summary]
canon inbox explain --inbox <INBOX.json> --event-key <KEY> [--policy <POLICY.json>] [--emit json|summary]
canon inbox stats --inbox <INBOX.json> [--policy <POLICY.json>] [--emit json|summary]
canon inbox export-review --inbox <INBOX.json> [--out <REVIEW.json>] [--policy <POLICY.json>] [--limit <N>] [--cursor <CURSOR>] [--event-kind <KIND>...] [--reason-code <REASON>...] [--field-role <ROLE>...] [--partition <KEY>...] [--emit json|summary]
canon inbox apply-review --inbox <INBOX.json> --review <REVIEW.json> --expected-inbox-hash <HASH> --out <GROUPS.json> [--emit json|summary]
canon inbox plan-entity --inbox <INBOX.json> --expected-inbox-hash <HASH> --out <REQUEST.json> [--policy <POLICY.json>] [--event-key <KEY>...] [--limit <N>] [--mode cluster|link] [--emit json|summary]
canon registry build --source <SOURCE> --seed <SEED> --seed-column <COLUMN> --output <DIR> --version <VER> [--incremental] [--max-rows <N>] [--max-bytes <N>] [--batch-size <N>] [--rate-limit-ms <MS>] [--provider-config <KEY=VALUE>] [--json]
canon registry init --registry <DIR> --registry-id <ID> --prefix <PREFIX> [--zero-pad <N>] [--description <TEXT>] [--emit json|summary | --json]
canon registry export --format dbt-seed|search-index|key-crosswalk|relations-seed|entity-card|lookup-snapshot|link-evidence (--registry <REGISTRY>|--registries <MAP>) [--out <PATH>] [--from <A> --to <B>] [--namespace <CONTEXT>] [--source-file <FILE>...] [--canonical-type <TYPE>...] [--rule-id-prefix <PREFIX>...] [--canonical-iri-prefix <PREFIX>] [--schema-out <schema.yml>] [--anti-collapse-test-out <test.sql>] [--id <ID>...] [--max-bytes <N>] [--parquet] [--emit json|summary | --json]
canon registry providers [--emit json|summary | --json]
canon registry provider-schema <PROVIDER> [--emit json|summary | --json]
canon registry search [--source <SOURCE>] --seed <SEED> --seed-column <COLUMN> --cache <DIR> [--replay] [--rate-limit-ms <MS>] [--provider-config <KEY=VALUE>]
canon registry provider-index --database <PATH> (--input-manifest <JSON> --profile <YAML> | --snapshot <DIGEST> (--key <KEY> | --candidate <VALUE>)) [--max-fanout <N>]
canon registry search-evidence [--source <SOURCE>] --observations <JSONL> --profile <YAML> [--cache <DIR>] [--input-manifest <JSON>] [--provider-config <KEY=VALUE>] [--emit json|observations|evidence]
canon registry next-id [PREFIX] --registry <DIR> [--zero-pad <N>] [--emit plain|json | --json]
canon registry check-id <ID> [--registry <DIR> | --registries <MAP_YAML>] [--emit json|summary | --json]
canon registry identity --registry <DIR> [--ref <REF>] [--emit json|summary | --json]
canon registry add-entry --registry <DIR> --alias-file <FILE> --canonical-id <ID> --input <INPUT> --rule-id <RULE> [--canonical-type <TYPE>] [--scope DIMENSION=VALUE]... [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]
canon registry add-entries --registry <DIR> --from <FILE.jsonl> [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]
canon registry mint --registry <DIR> [--canonical-id <ID> | --prefix <PREFIX>] --canonical-type <TYPE> --with-alias <FILE=INPUT:RULE_ID>... [--scope DIMENSION=VALUE]... [--bump patch|minor|major | --next-version <VER>] [--create-alias-file] [--no-lint] [--emit json|plain | --json]
canon registry mint-batch --registry <DIR> [--prefix <PREFIX>] --canonical-type <TYPE> --from <FILE.jsonl> [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]
canon registry default-id-scheme --registry <DIR> --prefix <PREFIX> [--zero-pad <N>] [--strict] [--bump patch|minor|major | --next-version <VER>] [--emit json|plain | --json]
canon registry scope-policy --registry <DIR> (--optional-dimension <DIM>... | --remove-dimension <DIM>...) [--bump patch|minor|major | --next-version <VER>] [--emit json|plain | --json]
canon registry diff --old <OLD_REGISTRY> --new <NEW_REGISTRY> [--emit json|summary | --json]
canon registry audit <SEED> --registry <REGISTRY> --column <COLUMN> [--emit json|summary | --json] [--max-rows <N>] [--max-bytes <N>]
canon registry correct --registry <DIR> --from <CORRECTIONS.jsonl> (--next-version <VER>|--bump patch|minor|major) [--rules <RULES.yaml>] [--expect-base <HASH>] [--dry-run] [--emit json|summary | --json]
canon registry lint <REGISTRY> [--profile standard|org|strategy|auto] [--emit json|summary | --json]
canon strategy profile <INPUT> [--emit json|summary] [--max-rows <N>] [--max-bytes <N>]
canon strategy audit --schema <PROFILE.json> --script <SCRIPT> --suite <DIR> [--emit json|summary]
canon strategy resolve --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> [--emit json|summary]
canon strategy register --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --script <SCRIPT> --script-id <ID> --language <LANG> --grade operator-attested|proof-attested --next-version <VER> [--operator <ID> --reason <TEXT> --attested-at <RFC3339>] [--verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json>] [--rule-id <RULE>] [--emit json|summary] [--no-witness]
canon strategy update --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --script <SCRIPT> --script-id <ID> --language <LANG> --next-version <VER> [--operator <ID> --reason <TEXT> --attested-at <RFC3339>] [--verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json>] [--emit json|summary] [--no-witness]
canon strategy deprecate --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --operator <ID> --reason <TEXT> --next-version <VER> [--attested-at <RFC3339>] [--emit json|summary] [--no-witness]
canon strategy promote --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json> --next-version <VER> [--emit json|summary] [--no-witness]
canon strategy list --registry <REGISTRY> [--key-type schema|task] [--grade operator-attested|proof-attested] [--status active|deprecated] [--emit json|summary]
canon strategy explain --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> [--emit json|summary]
canon strategy diff --old <OLD_REGISTRY> --new <NEW_REGISTRY> [--emit json|summary | --json]
canon entity run <ROWS> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--cache-mode enabled|disabled] [--suite <DIR>] [--emit json|summary] [--no-witness]
canon session init --goal <GOAL> (--registry <REGISTRY_DIR> | --registries <MAP_YAML>) --work-dir <DIR> [--entity-kind <KIND>] [--registry-id <ID>] [--prefix <PREFIX>] [--zero-pad <N>] [--emit json|summary]
canon session ingest <SESSION> <OBSERVATIONS.jsonl|-> [--expect-digest blake3:<HEX>] [--artifact <ARTIFACT.json> --receipt <RECEIPT.json>] [--rows-field <FIELD> --column-map <MAP.yaml>] [--emit json|summary]
canon session assert <SESSION> (<EVIDENCE.jsonl|-> [--expect-digest blake3:<HEX>] [--artifact <ARTIFACT.json> --receipt <RECEIPT.json>] [--rows-field <FIELD> --column-map <MAP.yaml>] | --adjudications <DECISIONS.yaml>) [--emit json|summary]
canon session solve <SESSION> --rules <RULES.yaml> [--what-if <EXTRA.jsonl>|--relationship-profile <YAML>] [--emit json|summary]
canon session rules init [--out <RULES.yaml>] [--emit json|summary]
canon session rules validate <RULES.yaml> [--emit json|summary]
canon session commit <SESSION> (--next-version <VER>|--bump patch|minor|major) [--expect-base <HASH>] [--emit json|summary]
canon session status <SESSION> [--rules <RULES.yaml>] [--emit json|summary]
canon session explain <SESSION> <OBS_ID|SURFACE|cluster:CLUSTER_ID> [--relationship-profile <YAML>] [--emit json|summary]
canon session frontier <SESSION> [--seed-entity <SURFACE_OR_ID>] [--shard <INDEX/TOTAL>] [--limit <N>] [--include-candidates] [--guidance <FILE>] [--emit json|summary]
canon session frontier claim <SESSION> --worker <ID> --limit <N> --ttl-secs <SECONDS> [--include-candidates] [--emit json|summary]
canon session frontier release <SESSION> --claim-id <CLAIM_ID> [--emit json|summary]
canon session frontier record <SESSION> --guidance <FILE>
canon session next <SESSION> [--seed-entity <SURFACE_OR_ID>]
canon session export <SESSION> --format evidence-closure --out <DIR> [--outcome <OUTCOME_REF>] [--emit json|summary]
canon session derive <SESSION> [--profile <PROFILE.yaml> | --builtin-profile organization-name-review] [--strategy <STRATEGY.yaml>] [--no-registry-candidates] [--emit json|summary] | canon session derive --show-profile organization-name-review
canon session sample <SESSION> [--stratum tier_a|tier_b|tier_c|standalone|neighbourhood] [--count <N>] [--seed <SEED>] [--entity-type <TYPE>] [--blind] [--seed-entity <SURFACE_OR_ID>] [--score <LABELS.jsonl>] [--emit jsonl|json|summary]
canon entity link <REFERENCE> <TARGET> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--suite <DIR>] [--gold <GOLD.jsonl>] [--write-back] [--emit json|summary] [--cache-mode enabled|disabled] [--max-candidates <N>] [--max-rows <N>] [--max-bytes <N>] [--no-witness]
canon entity calibrate sweep <RESULT|EVIDENCE> --gold <GOLD.jsonl> --strategy <STRATEGY.yaml> [--emit json|summary]
canon entity calibrate em <EVIDENCE.jsonl> --strategy <STRATEGY.yaml> [--emit json|summary]
canon entity prepare <ROWS> --profile <PROFILE> --registry <REGISTRY> --work-dir <DIR>
canon entity index build <ROWS> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--emit json|summary]
canon entity block <ROWS> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--emit jsonl|summary]
canon entity block preflight <ROWS> --profile <PROFILE> --strategy <YAML> [--sample-pct <N>] [--work-dir <DIR>] [--emit json|summary]
canon entity candidate-recall --manifest <MANIFEST.json> --candidates <CANDIDATES.jsonl> --diagnostics <DIAGNOSTICS.json> --exact-bucket-count <N> [--emit json|summary]
canon entity evidence <ROWS> [--profile <PROFILE>] --strategy <YAML> --candidates <JSONL> --registry <REGISTRY> [--work-dir <DIR>] [--emit jsonl|summary]
canon entity solve <ROWS> [--profile <PROFILE>] --strategy <YAML> --evidence <JSONL> --registry <REGISTRY> [--work-dir <DIR>] [--emit json|summary]
canon entity audit <RESULT.json> --suite <DIR> [--emit json|summary]
canon entity promote <RESULT.json> --audit <AUDIT.json> --registry <REGISTRY> --next-version <VER> [--emit json|summary]
canon entity apply <RESULT.json> --rows <ROWS> --registry <REGISTRY> [--column <COL>] [--output <PATH>] [--work-dir <DIR>] [--require-full-resolution|--allow-partial-output] [--emit json|summary]
canon entity review export <RESULT.json> [--artifact queue|native-review] [--group-by signature] [--emit json|csv|html] [--include resolved|escrow|contradictions|all]
canon entity review import <REVIEW.json|csv> (--registry <REGISTRY> --next-version <VER> | --session <SESSION_DIR> --reviewer <REVIEWER>) [--audit <AUDIT.json>] [--source-review <NATIVE_REVIEW.json>] [--emit json|summary]
canon entity explain <RESULT.json> --row <ROW_ID>|--surface-id <SURFACE_ID>|--canon-id <CANON_ID>|--escrow-id <ESCROW_ID> [--emit json|summary]
canon entity profile list [--emit json|summary]
canon entity profile init <PROFILE> --output <PATH>
```

`canon temporal relation finalize` canonicalizes supplied
`canon.identity.relation.v1` facts through the native interval, provenance,
deduplication, and graph-constraint validator, recomputing the generated relation
and edge IDs. It validates declared evidence fields without verifying the cited
source, accepting identity truth, creating aliases, or writing a registry. A
relation's review disposition does not turn its edge into an equality fact; lookup
changes require a separate identity fact.
`canon temporal compile` continues to treat relation sidecars as opaque,
hash-bound projection references and does not load or validate their contents.
Finalizing a relation fact does not attach it to a temporal alias package.

Project `run` validates `canon.project.plan.v1`, checks declared side-effect
policy, reuses fully validated `canon.project.run.v2` receipts and output bytes,
and can execute pending nodes only through registered internal offline
executors. The first deliberately narrow executor is `copy-file-v1`, which
rechecks a declared input digest and publishes one declared output. Unknown or
unsafe executor declarations refuse before publication. Each output and receipt
uses atomic single-file publication; output-plus-receipt and multi-output
transactionality remain open.

Geo leaf command boundary: `canon geo materialize-address-evidence --request`
consumes `canon_geo_address_parcel_evidence_request.v0` and its nested
`canon_geo_address_parcel_bridge_request.v0`, evaluates only local address/PAD
artifacts, and emits `canon_geo_address_parcel_evidence_bundle.v0` containing
`canon_geo_address_parcel_bridge.v0`. It is offline address/PAD -> typed parcel
existential evidence, not live acquisition, not truth measurement, and valid
unsupported cases may diagnostically abstain instead of emitting an empty hard
constraint. Each source-record association must also carry Canon's BLAKE3 of the
normalized PAD member payload used by the bridge. This prevents an id-only
binding from silently changing the lot/address payload, but it does not
authenticate the upstream PAD row or replace an acquisition receipt.

Arguments:
- `<INPUT>`: CSV, JSONL, Parquet or XLSX file with IDs to canonicalize. Format is detected by file extension: `.csv` and `.tsv` are parsed as CSV; `.jsonl` and `.ndjson` are parsed as JSONL; `.parquet` and `.xlsx` are read by the shared `cmdrvl-tabular` reader. Files with unrecognized or missing extensions are REFUSAL (`E_PARSE`). Use `-` for stdin (JSONL only; CSV requires seekable input for delimiter detection).

Options:
- `--registry <PATH>`: Registry directory (versioned). Required.
- `--column <COLUMN>`: Column containing IDs to resolve (CSV column name or JSONL field name). Required. Uses the same identifier encoding as `rvl` (`u8:<...>` or `hex:<...>` for ambiguous names).
- `--sheet <NAME|INDEX>`: Worksheet of a `.xlsx` input, by exact name or 0-based index. Without it a workbook with more than one visible sheet is refused. With any other input it is a REFUSAL (`E_PARSE`).
- `--scope DIMENSION=VALUE`: Optional exact lookup scope binding; repeatable. Core dimensions are `dataset`/`deal`, `jurisdiction`, `source_system`, and `profile`. Scoped registry entries require the matching query scope.
- `--emit <json|csv>`: What goes to stdout. Default: `json` (mapping artifact). `csv` emits the original file with a canonical ID column appended — making `canon` a pipeline stage, not just an artifact producer. CSV input only; `--emit csv` with JSONL, Parquet or XLSX input is a REFUSAL (`E_EMIT_FORMAT`).
- `--canon-column <NAME>`: Name of the appended canonical ID column. Default: `<COLUMN>__canon` (e.g., `cusip__canon`). Only meaningful with `--emit csv`; ignored otherwise.
- `--map-out <PATH>`: Write the JSON mapping artifact to this file. Only meaningful with `--emit csv` — provides the mapping sidecar for `pack` or audit. Without it, `--emit csv` produces no JSON artifact (the witness ledger still records the run). Ignored with a stderr warning in `--emit json` mode (the mapping already IS stdout).
- `--max-rows <N>`: Refuse if input exceeds N data rows (raw row count including duplicates, excluding header). This is an I/O budget, not a cardinality limit — contrast with `summary.total` which counts unique values.
- `--max-bytes <N>`: Refuse if input file exceeds N bytes. For regular files, checked via file size before reading. For stdin (`-`), bytes are counted during streaming; refusal triggers as soon as the limit is exceeded (partial output may have been buffered — in JSON mode this is safe since output is emitted at end; stdin is JSONL-only so CSV mode is not affected).
- `--explicit`: Show `input` and `canonical_id` values verbatim in `--emit json` output. By default these values are masked as `"[REDACTED]"` for zero-retention safety and the envelope reports `"redacted": true`; with `--explicit` they are shown and `"redacted": false`.
- `--plain-json-values`: Only valid with `--explicit`. Emit valid UTF-8 JSON `input` and `canonical_id` values without the `u8:` prefix and add `input_encoding` / `canonical_id_encoding` metadata. Values with ASCII control bytes or non-text bytes remain `hex:<hex-bytes>` with `"hex"` metadata. The default `--explicit` contract remains lossless `u8:`/`hex:` identifier encoding.
- Bare `canon` (no arguments): print a short agent-oriented orientation to stderr — the canonical lookup command plus pointers to `canon --help`, `canon doctor --json`, `canon doctor triage --json`, `canon capabilities --json`, `canon robot-docs guide`, `canon --describe`, and `canon --schema` — and exit 2. Stdout stays empty so pipelines are unaffected. This replaces the bare clap "required arguments" error.
- Intent inference for legible-but-wrong invocations (deterministic, edit distance 1):
  - An unknown long flag within one edit of a known core flag (e.g. `--regisry`, `--colum`, `--explcit`) is rejected with `error: unknown flag '<flag>'` plus `did you mean '--<flag>'?` on stderr, exit 2. Unknown flags with no near match defer to the standard clap error.
  - A misspelled top-level subcommand that would otherwise be swallowed as the positional input (e.g. `canon regstry --registry ... --column ...`) refuses with `E_PARSE`, `detail.suggested_subcommand`, and `next_command: canon <subcommand> --help` — but only when the positional value does not exist as a file, so real input files are never hijacked.
- `--version`: Print `canon <semver>` and exit 0.
- `--describe`: Emit `operator.json` as JSON to stdout and exit 0. This is the spine's standard tool identity record, an `operator.v1` document (`tool_version`, `contract_version`, `commands`, `exit_codes`, `refusals`, `env_vars`, `formats`, `side_effects`, `pipeline`, plus canon's own per-command detail) — used by orchestrators and `pack` to introspect tools without running them. `canon capabilities --json` prints the same bytes.
- `--schema`: Print JSON Schema for the mapping artifact (`canon.v0` object) to stdout and exit 0. This is the schema for `--emit json` output and `--map-out` sidecar, not a description of CSV output format.
- `--no-witness`: Suppress witness ledger append.
- `canon doctor [--json]`, `canon doctor capabilities [--json]`, and `canon doctor triage [--json]`: read-only reports in the CMD+RVL family contract `cmdrvl.doctor.v1` (`schema_version`, `mode` of `health`, `capabilities` or `triage`, `tool`, `tool_version`, `healthy`, `findings[]`; `contract` in capabilities mode is the `operator.v1` document identical to `canon capabilities --json`; `next_actions` in triage mode). They exit `0` when compiled contract parity is healthy and `1` when the report is emitted but unhealthy (`healthy` is false exactly when a finding has severity `error`); `2` is for CLI/refusal errors only. The retired per-tool schema ids were `canon.doctor.health.v1`, `canon.doctor.capabilities.v1`, and `canon.doctor.triage.v1`; the old `contract` string is now `read_only_contract`. `canon doctor robot-docs` emits read-only text with exit `0`.
- Deprecated aliases: `canon doctor health [--json]` is `canon doctor [--json]`; `canon doctor --robot-triage` and `canon --robot-triage` are `canon doctor triage --json`. Their bytes and exit codes are identical to the canonical forms.
- `canon capabilities [--json]` and `canon robot-docs guide`: top-level commands that agents guess from the sibling spine tools. `canon capabilities --json` prints the `operator.v1` contract (the same bytes as `canon --describe`; spine-rules asserts this); without `--json` it prints a short text summary. `canon robot-docs guide` prints an agent-oriented markdown guide to the discovery surfaces and exits `0`. None has a `--fix` surface (an unsupported flag exits `2`), and none requires `--registry` or `--column`.

### Config footprint and witness ledger

`canon` is self-contained under the CMD+RVL configuration root for implicit state. Ambient witness appends resolve in this order:

1. `EPISTEMIC_WITNESS` when explicitly set by the operator.
2. `~/.cmdrvl/state/witness/witness.jsonl` as the default managed state path.

On first default use, `canon` copy-migrates an existing legacy `~/.epistemic/witness.jsonl` or `.epistemic/witness.jsonl` ledger into the canonical path. It never deletes or moves legacy files. Migration and deprecation notices are path-only JSONL records under `~/.cmdrvl/migrations/applied.jsonl` and `~/.cmdrvl/notices/deprecated-paths.jsonl`; file contents and secret values are never recorded.

### Registry maintenance subcommands

`canon` also exposes explicit registry-maintenance workflows that reuse the normal exact-match parser and lookup semantics without changing the `canon.v0` resolution contract.

`canon registry build --source <SOURCE> --seed <SEED> --seed-column <COLUMN> --output <DIR> --version <VER> [--incremental] [--max-rows <N>] [--max-bytes <N>] [--batch-size <N>] [--rate-limit-ms <MS>] [--provider-config <KEY=VALUE>] [--json]`
- materializes a standard registry directory from a provider-backed seed corpus using the same dedup semantics as normal resolution
- writes `registry.json`, mapping files, and `_build.json` provenance
- exits `0` on successful materialization, `2` on refusal
- partial provider failures are preserved in the JSON report and warned on stderr; successful mappings still land in the registry directory
- `--provider-config` is repeatable and carries provider-specific options such as OpenFIGI `id_type`, `base_url`, or corpus-wide mapping filters such as `exchCode=US`
- OpenFIGI is a corpus-scoped securities identifier provider for CUSIP, ISIN, and SEDOL seeds; it is not CMBS-specific and is not an organization identity source
- OpenFIGI mapping filters are passed through only during provider-backed materialization. Supported static filter keys are `exchCode`, `micCode`, `currency`, `marketSecDes`, `securityType`, `securityType2`, `optionType`, `includeUnlistedEquities`, `strike`, `contractSize`, `coupon`, `expiration`, and `maturity`; all non-secret filter values are recorded in `_build.json`.
- identifier-heavy OpenFIGI workflows should extract identifiers from source tapes, normalize/dedupe them, split CUSIP/ISIN/SEDOL into separate seed files, run one build per id type, publish static registries, and use `--incremental` for refreshes
- provider implementation and regression tests should use a local `twinning rest` fixture through `--provider-config base_url=...`; live OpenFIGI calls are maintenance operations, never normal lookup behavior

`canon registry export --format dbt-seed|search-index|key-crosswalk|entity-card --registry <REGISTRY> --out <PATH> [--namespace <CONTEXT>] [--source-file <FILE>...] [--canonical-type <TYPE>...] [--rule-id-prefix <PREFIX>...] [--canonical-iri-prefix <PREFIX>] [--schema-out <schema.yml>] [--anti-collapse-test-out <test.sql>] [--id <ID>...] [--max-bytes <N>] [--emit json|summary | --json]`
- exports a versioned flat registry into a downstream artifact without changing normal lookup semantics or mutating registry files
- applies explicit narrowing filters before deterministic first-match deduplication; `--namespace` is required for `dbt-seed` so transform consumers cannot accidentally treat a full shared registry as one context
- `dbt-seed` writes a deterministic CSV with `namespace`, `source_input`, `normalized_key`, `canonical_id`, `canonical_iri`, `canonical_type`, `alias_kind`, `rule_id`, `match_source`, registry provenance, source file, and entry order
- `dbt-seed` can also write a companion dbt `schema.yml` and an anti-collapse singular test asserting one `(namespace, normalized_key)` does not map to multiple canonical IDs
- `search-index` writes a self-describing SQLite artifact with `metadata`, `entities`, `aliases`, `external_keys`, `entity_context`, `scoring_tiers`, `field_weights`, `alias_kind_weights`, and FTS5-backed `aliases_fts`; `entity_context` is assembled from the same relation and cannot-link view as entity cards
- `key-crosswalk` writes a deterministic CSV: one row per canonical ID that holds at least one key alias (rule ids `SESSION_KEY_<NAMESPACE>`, written by `session commit`), columns `canonical_id,canonical_type,primary_name` then one column per key namespace present, several values of one namespace joined with `;` in sorted order; a key value is never a primary name and an ID with no key has no row
- `canonical_iri` is generated by prefixing bare canonical IDs with `--canonical-iri-prefix` (default `cmdrvl:`); IDs that already look like IRIs or URLs are preserved
- `entity-card` writes one deterministic JSON document per canonical ID to `<out>/<id>.json`; `--id` restricts the documents and `--max-bytes` applies the documented drop order while preserving identity, registry, status, successor, primary name, authoritative keys, part-of, and founding evidence
- `lookup-snapshot` (bd-5e8p) writes the whole lookup index to one JSON file (`canon.registry_lookup_snapshot.v1`): every entry in index order (mapping file, then position), `scope_required` (what a bare lookup of the registry would be refused for), and what lookup reports for each superseded id. It takes only `--registry`, `--out` and `--emit`: a filtered snapshot would answer differently from the registry. `canon::portable::lookup_snapshot_json` reads it; the entry-qualification function is shared with the SQLite lookup (`src/portable/snapshot.rs`)
- in-memory library API (bd-5e8p), `src/portable`: `normalize_identifiers`, `lookup_snapshot_json`, `emit_observation_sidecar`, JSON text in and out, no file, database, network or clock. `crates/canon-core` is a separate package that includes `src/keys`, `src/namekit`, `src/identity_scope.rs` and `src/portable` by path and is checked for `wasm32-unknown-unknown` in CI. Not built: scoped snapshot lookup (refused as `scope_required`), JavaScript bindings, and any ingestion of sidecars
- the embedded normalization spec is generic (`canon_registry_search_key.v0`): ASCII uppercase, then remove every non-ASCII-alphanumeric character
- emits `canon_registry_export.v0` JSON or a human-readable summary; exits `0` on successful export, `2` on refusal

`canon registry providers [--emit json|summary | --json]`
- lists providers available for registry materialization or candidate search with their id, name, description, and supported seed columns
- emits `canon_registry_providers.v0` JSON (default) or a human-readable summary; deterministic and offline (no provider call)
- the same catalog is exposed under the top-level `providers` key in `canon --describe`/`operator.json`, and a test guards the two against drift

`canon registry provider-schema <PROVIDER> [--emit json|summary | --json]`
- emits the machine-discoverable `--provider-config` option contract for one provider as `canon_registry_provider_schema.v0`: option keys, value types (`string`, `bool`, `enum`, `url`, `integer`, `numeric_interval`, `date_interval`), required status, secret flags, environment fallbacks, defaults, examples, mutual exclusions, and the interval encoding rule
- `--provider-config` is generic transport at the CLI boundary; each provider owns and publishes its option schema. The allowed keys, secret status, and validation rules are therefore discoverable through canon, not only through prose or source, so skills and agents read the schema instead of hard-coding option lists
- secret options (e.g. OpenFIGI `api_key`) are flagged `"secret": true` so agents do not echo their values; this matches `_build.json` redaction
- the OpenFIGI schema is derived from the same constants the resolver validates against, so the published contract cannot drift from runtime behavior; tests assert this and never contact `api.openfigi.com`
- an unknown provider refuses with `E_PARSE`, the available provider ids in `detail`, and `next_command: canon registry providers --emit json`; deterministic and offline

`canon registry search [--source <SOURCE>] --seed <SEED> --seed-column <COLUMN> --cache <DIR> [--replay] [--rate-limit-ms <MS>] [--provider-config <KEY=VALUE>]`
- Both search commands default to `openfigi-search`. `registry providers` lists installed sources. `provider-schema` reports operations, grain and offline support. Choose a build source for materialization. Unsupported operations and unknown sources refuse with `E_PARSE` before reading inputs or creating a cache.
- With `--source gleif`, supply a local match profile and explicit revision through `--provider-config profile=gleif.yaml --provider-config revision=2026-03-01`. The profile binds the scope and as-of date. The API supplies current records and the offline profile checks their dates. Each LEI batch records returned and missing identifiers. Name and full-text queries collect candidates. The capture follows declared parent and exception links by default. Set `relationships=all` to include children. Only complete page chains can publish a snapshot. Use the returned manifest with `registry provider-index` or `registry search-evidence`. Both verify retained bytes offline.
- With `--source sec-edgar`, use the SEC match profile and an explicit revision. Acquisition requires a descriptive organisation and contact email in `SEC_EDGAR_USER_AGENT` or `--provider-config user_agent=…`. The default delay is 150 ms across both SEC hosts. The two directory indexes determine a bounded, deduplicated shortlist from CIKs, exact names and tickers. A shortlist exceeding `max_candidates` or any failed submission withholds the entire cut. For a refresh, pass `previous=PATH` to conditionally revalidate the two indexes against a verified prior manifest. Replay uses the retained response bytes without credentials. Only the submissions JSON for the shortlisted CIKs is requested.
- The default source collects instrument candidates from OpenFIGI `/v3/search` for each distinct query in the seed column. `canon registry provider-schema openfigi-search` describes filters, `base_url`, credential fallback, and `max_pages` (default 10).
- emits `canon.openfigi.search_candidates.v1` with the query and filters, candidate records in page order, and page receipts carrying a SHA-256 digest and UTC capture time. When a cursor remains at the page limit, the set is `truncated: true` with status `incomplete_pagination`. Search does not select a FIGI or write registry mappings or session assertions.
- the cache stores request receipts in `openfigi-search/<request digest without prefix>.json` and exact response bytes in `oci/blobs/sha256/`. Endpoint, query, filters, and page limit identify a capture. Credentials are kept out of receipts. A repeated request uses the existing capture, and `--replay` refuses instead of using the network if the capture is missing or invalid. Use a new cache directory for a fresh capture.

#### Frozen search evidence

`canon registry provider-index --database index.sqlite --input-manifest input.json --profile profile.yaml` verifies the frozen source, facts and locators before activating a SQLite snapshot. Each indexed fact uses its cited `record_id` as `fact_key`. The index binds the source, parser, scope, namespace and candidate field. An ordinary full input starts a new sequence at zero.

A delta declares `delta.previous` with the current snapshot digest, `delta.sequence` with the next integer and `delta.deletion` with `explicit_tombstone`. Its cited records carry `operation` equal to `upsert` or `delete`. A tombstone closes the old postings and retains its source record. Optional effective dates are checked against the cited row. A missing predecessor, skipped sequence or changed scope refuses the transaction.

Use `--snapshot <DIGEST> --key <KEY>` for a normalized namespace lookup or `--snapshot <DIGEST> --candidate <VALUE>` for exact candidate matches. Readers already open retain their snapshot across refresh. New readers check the current digest. A set above `--max-fanout` returns `complete: false`, no facts and the number of postings visited through the first excess match.

The CLI caches complete selector joins in the index, including empty results. A hit reports `cache_hit: true` and visits zero postings. A move invalidates both old and new selectors, a tombstone invalidates the retired selectors, and a profile digest change invalidates all joins. A delta carries forward the digests of unmentioned parts. The cache holds candidate facts for this profile and fanout only. Filing-specific decisions require a fresh projection.

`canon registry search-evidence --source frozen --input-manifest input.json --observations filings.jsonl --profile profile.yaml` verifies a local `canon.provider.input.v1` package offline. The manifest pins the profile bytes, version, package bindings, grain, scope and as-of. The profile's `projection` names a `namespace`, a `match_field` and a `surface_field`. The filing's `entity_type`, `context.scope` and `attrs.as_of` must match the profile. Its scalar `attrs` match field selects candidates by exact equality.

The cited raw record must support the projected fields, identifier namespace, as-of, veto and the fact's `value` at the field locator. A unique candidate with `veto` equal to the string `false` and independent known ancestry can emit `same_key` when both sides share the normalized identifier. A filing without that namespace can receive unkeyed `attribute_agreement` subject to session rules. Overlapping origin sets count transitively. Incomplete packages, ambiguous matches, stale records and conflicts stay in diagnostics.

The `canon.provider.search_evidence.v1` report binds the manifest, profile, filing cut and ordered JSONL streams by BLAKE3. Stage the report and both streams from identical inputs. `canon::registry::projection::verify` replays the projection and compares the staged bytes before intake. Use `--cache` for the default `openfigi-search` source. Frozen interpretation requires `--input-manifest` and rejects `--cache` and `--provider-config`.

#### OpenFIGI search evidence

`canon registry search-evidence` replays the same cache offline. Filing observations carry `obs_id`, `entity_type`, `surface`, and scalar `attrs` with `currency`, `subtype`, and `maturity` (YYYY-MM-DD or YYYY-MM). Set `attrs.issuer` to name an issuer separately from the instrument surface. `attrs.openfigi_query` overrides the query, which otherwise comes from the issuer or surface. Supply the capture's provider options, including the endpoint override and page limit when used.

**GLEIF.** The `canon.gleif.match_profile.v1` profile binds organisation grain, scope, date and optional jurisdictions. A `canon.gleif.snapshot.v1` manifest supplies `scope`, `as_of`, `profile_blake3`, `origin_ids` and the BLAKE3 `files` map. Use `golden_copy_dir` with `lei2.csv`, `rr.csv` and `re.csv`, or supply `level1`, `level2` and `exceptions` lists of CSV, JSON arrays or JSONL shards. Portable cuts use `canon.provider.input.v1`, `canon.gleif.fact.v1` and the projection `{namespace: lei, match_field: lei, surface_field: legal_name}`. Each cited row specifies `source_role` as `entity`, `relationship` or `exception`.

The adapter compares exact validated LEIs. It keeps legal and alternate names, registration and entity status, dates, reporting exceptions and successors in the match report. A supported parent edge runs from the parent to the child. Direct and ultimate accounting consolidation have separate roles. Validity uses `[start, end)` by default. Recording dates are separate. Relationships require independently grounded endpoints. A successor does not redirect exact lookup.

**SEC submissions.** Use `canon.sec_edgar.match_profile.v1` with `grain: organisation`, `scope`, `as_of` (YYYY-MM-DD), and optional `jurisdictions` and `sic` lists. The local `canon.sec_edgar.snapshot.v1` manifest pins the profile with `profile_blake3`, repeats scope and date, lists `origin_ids`, and declares `index_dir` and either `submissions_zip` or `submissions_dir`. Its `files` map binds relative paths to BLAKE3 digests for both directory indexes and the ZIP or each selected JSON file. Use `ciks` and/or exact `names` to select the cohort. `registry provider-index` verifies the entire declared cut before publishing it. Only selected `CIK##########.json` members are decoded.

The SEC adapter checks the requested and returned CIK, both index sources, the filing scope, dates and independent origins. Only a shared CIK supports a current name. Former names use the half-open interval `[from, to)` and remain dated evidence. Tickers, exchanges, EIN and other metadata stay in the report. A portable `canon.provider.input.v1` cut uses the same profile with its pinned package bindings and projection `{namespace: cik, match_field: cik, surface_field: name}`. Each fact cites its original submissions entity's CIK. SEC interpretation accepts a complete frozen cut or an explicitly pinned SQLite index.

A minimal YAML profile contains `version: canon.openfigi.match_profile.v1`. Optional settings are:

- `subtype_fields` in priority order, default `[security_type, security_type2, security_description]`. `subtype_aliases` maps a subtype to equivalent spellings and `descriptor_subtypes` maps it to whole-token phrases. `distinct_subtypes` protects declared subtype names from being aliases of another subtype or reassigned by a descriptor rule. Conflicting protected types on one candidate stay in review. Canon supplies case and punctuation folding. Profiles supply vocabulary and distinctions.
- `maturity_fields`, default `[ticker, security_description]`, must yield one consistent strict MM/DD/YY or MM/DD/YYYY date in 1990–2099. `month_boundary_days` enables corroboration within 1–3 days across a month boundary for month-precision filings.
- `issuer_aliases` maps issuers to explicit alternative names. `ticker_prefixes` supplies exact corroborating prefixes for unnamed records or for a declared rename whose provider name omits the original tier. `issuer_tier_equivalences` declares disjoint groups of protected tier tokens, such as `[[HOLDINGS, HOLDCO]]`. Canon folds dotted initials, common domain endings and equivalent legal suffixes. A provider may omit one unprotected trailing legal form if the rest of the name agrees. A 22–26 character prefix is compared after punctuation folding. With `allow_clipped_issuer_tiers: true`, the prefix must come from the filing issuer and completing its last token must recover every protected tier.
- `corroborate_sibling_tickers: true` lets an unnamed provider record use a named record with the same first ticker token in the complete candidate set. A conflicting or unproven name sharing that token prevents corroboration. The assertion cites the sibling FIGI and response receipt.
- Issuer comparison folds straight and curly apostrophes between letters while preserving tier boundaries. Set `word_boundary_truncation_limit: 20` to accept legacy OpenFIGI names cut at a whole word. The prefix must have at least two words and 12 characters. Adding the next word must exceed the configured limit, and the omitted words must contain no protected issuer tier.
- `seniority_tokens: [1L, 2L, SUB, UNSEC]` declares the vocabulary for optional `attrs.seniority`. When supplied, the filing value must agree with one distinct whole token in the security description. Omit the attribute to leave this comparison off.
- `currency_by_security_type: {PRIV PLACEMENT: USD}` suggests a currency when both the capture filter and description lack one. A compatible suggestion can emit an unkeyed `context_candidate` for review. It cannot override a conflicting code or establish currency for key assignment.
- `allow_deal_headers` defaults to false. Records with neither security type are excluded even when they are the only result. A perpetual ticker with no concrete date conflicts with a dated filing.
- `promotion` defaults to `[exact_day, exact_month_year]`. A profile can also select `day_within_4d`, `same_month_year`, or `month_end_rounding`. The last choice requires a provider date on the final calendar day of the same month as the filing. Cross-month dates can only corroborate.
- `prefer_proven_matches: true` permits a unique promotable match to take precedence over records missing only the issuer name or maturity. Conflicting duplicates, multiple candidates with proven attributes, and other missing or conflicting signals can still prevent promotion.

Only an untruncated set with one eligible FIGI and agreeing issuer, currency, subtype, and profile-authorized maturity precision receives keys. Currency comes from the recorded filter or a whole ISO currency code in the description. A conflicting description code rejects the record. Ambiguity and missing attributes are visible in the JSON report.

Profiles that relied on the former built-in loan spellings can declare the same policy with:

```yaml
distinct_subtypes: [TERM, REV, DDTL, PIK TERM, CASH TERM]
subtype_aliases:
  TERM: [TERM LOAN]
  REV: [REVOLVER, REVOLVING, REVOLVING CREDIT]
  DDTL: [DELAY DRAW TERM, DELAYED DRAW TERM, DELAY DRAW TERM LOAN, DELAYED DRAW TERM LOAN]
```

A caller accepting PIK toggles as TERM can omit `PIK TERM` from `distinct_subtypes` and declare it as a TERM alias.

`--emit observations` streams separate provider observations. `--emit evidence` streams assertions referencing the existing filing IDs and the new provider observations. Exact matches emit `attribute_agreement`, or `same_key` if the filing independently carried that key. Corroboration emits `context_candidate` without provider keys. Assertions retain the receipt's SHA-256 and capture time. Their session provenance carries the BLAKE3 digest of the verified response bytes. Ingest both observation sets before asserting the evidence, then use the session rule table to set acceptance policy.

`canon registry identity --registry <DIR> [--ref <REF>] [--emit json|summary | --json]`
- prints `canon_registry_identity.v0`: registry id and version, `package_digest`, and `content_hash`, the hash of the sorted `path / bytes / blake3` list over registry.json, every mapping file, `_anchors/*`, `_escrow/*`, `_build.json`, `relations.jsonl` and `corrections.jsonl`; the hash does not depend on the directory path or file order
- `--ref '[<registry id>:]<canonical id>@<registry version>#<closure hash>'` (split at the first `@` and the last `#`) prints `canon_registry_ref_check.v0`: `id_status` `current`, `superseded` (only a `SUPERSEDED_ID_ALIAS` entry resolves it; `resolves_to` names the survivor) or `unknown`, `version_match`, and `closure_found` (an entry of that id carries the closure hash in its `session_authority`, or a `corrections.jsonl` line does); a malformed reference is refused with the expected form
- `canon session commit ... --expect-base <content_hash>` (`kind=hash,kind=hash` per registry) refuses with `base_moved`, naming expected and actual, before any write when the directory's current `content_hash` differs; a solve already committed is an exact repeat and is not refused
- the `canon.entity.session.commit.v1` receipt hands the driver what to publish, in each `registries[]` entry (a commit spans several registries, so the blocks are per registry): `base` and `new` (`{version, content_hash, package_digest}` before and after), `changed_files` (`{path, change, blake3_before, blake3_after}` for exactly the files whose bytes differ, sidecar-only changes included), `closures` (`{outcome_ref, closure_hash, ref}` for the entries this commit wrote, `ref` being the pinned reference above), `commit_closure_hash` over them, and `export_command`, the argv that builds `<version>/search.sqlite`; the stored receipt and the CLI output carry the same blocks; `nothing_to_commit` and `already_committed` report `base` equal to `new`, `changed_files: []` and `closures: []`
- Solve omits a relation generated by `name_structure` when both endpoints resolve to the same incumbent in one registry and grain. It retains the assertion for explain, identifies it in `suppressed_relation_evidence_ids` and reports `suppressed_same_incumbent_relations` in solve and commit. When every cluster is already resolved and this is the only effect, commit returns `already_resolved` with exit 0 and leaves the registry version intact. Explicit and stored self-loops still raise `relation_self_loop`.
- reads only; canon uploads, syncs and publishes nothing

`canon session frontier <SESSION> [--seed-entity <SURFACE_OR_ID>] [--include-candidates] [--guidance <FILE>] [--emit json|summary]` and `canon session next <SESSION> [--seed-entity <SURFACE_OR_ID>]`

Review requirements follow the policy retained with the solve. Each alternative reports its own required kinds, additional distinct kinds and independent origins. If the recorded policy is unavailable, the item stays visible with no inferred requirements. Optional guidance uses caller-supplied capabilities, costs and hypothetical assertions. The solver evaluates these in memory. With guidance, the display limit applies to ranked requests after sharding. The ordinary queue stays available.
- `canon.entity.session.frontier.v1`, bound to `solve_hash`, refuses (`stale_solve`) when the solve is stale; reads only, offline
- `coverage` counts surfaces by key family and source. `unresolved_keys` lists key values and their sources. `components` groups open work by missing requirements or the need for human review. Each group reports the union of useful evidence kinds in `settles_with`. Read the complete alternatives and scoped requests per item in `work_items`. The ordinary view orders groups by ID. `terminal` counts unresolved nodes and `history_requests` identifies prior observations by scope and date.
- `--seed-entity` restricts the frontier to the seed's neighbourhood and adds `seed{unresolved_keys, unresolved_spellings, unresolved_units, history_requests}`
- `--include-candidates` adds a separate `discovery` list to frontier and lets claim assign candidates after ordinary work. Solve records eligible similarity evidence IDs alongside the solve generation, after applying the same component, relation and cannot-link constraints. Frontier binds each lease to the observation pair, ranks by typed scores when present, and reports pairs omitted from the review budget. Candidates require independent corroboration.
- `session solve --relationship-profile <YAML>` can add candidates from dated, typed paths to scoped registry neighbors. It requires at least two compatible neighbors and applies the same component exclusions. The profile limits posting size, path comparisons, candidate yield, and reserved review slots. Its derived evidence has context-only authority and leaves identity decisions to the tier rules.
- `discovery.bridge` requires a relation, direction and exported closure directory, plus a role for a role edge. A verified, overlapping directed edge extends a grounded path once. The extra hop consumes the comparison budget and cannot supply independent corroboration.
- `next` is the same data rendered as plain lines (equal to `frontier --emit summary`)
- `--shard INDEX/TOTAL` selects one deterministic shard of the frontier. In the ordinary view `--limit` caps items after sharding. In the guided view it caps displayed requests after ranking.
- `frontier record <SESSION> --guidance <FILE>` appends the supplied attempts to the lease stream after verifying the worker, claim and request. An identical retry records zero new attempts. Attempt metadata supplies no identity evidence.

An optional provider capability names an installed interpretation adapter, its declared origins, exact scope and date range. For a returned provider attempt, `provider_returns` maps the attempt ID to a portable cut. Verify the complete offline projection, bind the admitted pair to the active claim and retain the report digest and evidence ID with the attempt. Only ingest and assert supply the observation and evidence. A later solve must accept the pair using that evidence before guidance reports settlement. A changed policy or registry supersedes the earlier return.
- `frontier claim <SESSION> --worker <ID> --limit <N> --ttl-secs <S>` appends a time-limited lease for a disjoint batch to the session's frontier lease stream and emits `canon.entity.session.frontier.claims.v1` (`claim_id` is null when nothing is claimable); `frontier release <SESSION> --claim-id <ID>` ends a lease early (`released` is false for an unknown, released or expired claim); both write only the session work directory, bound to the current `solve_hash`

`canon session export <SESSION> --format evidence-closure --out <DIR> [--outcome <OUTCOME_REF>] [--emit json|summary]`
- writes, for every outcome of the session's latest commit (or one `--outcome`), `DIR/<64 hex of closure_hash>/` holding `closure.json` (the stored manifest byte for byte, so its blake3 is the `closure_hash` on the registry entry, relation line or cannot-link record), `observations.jsonl` (each stored record with `source_handles`: artifact_id, receipt_digest, result_digest, catalog_key, columns and row_hash, `null` when the observation does not carry one), `evidence.jsonl` and `rules.yaml`; without `--outcome` also `DIR/commit.json`, the stored closure set whose blake3 is the receipt's `closure_set_hash`
- outcome kinds are `minted_id`, `attached_alias`, `key_alias`, `relation` and `cannot_link`; relation lines and cannot-link records now carry `outcome_ref` and `closure_hash`
- stdout lists each closure with its sensitivity `{level, values, unstated_inputs}`: `public` only when every input states `public` and none is unstated; no stated sensitivity is never public
- deterministic (no clock, no session id in the closure directories); a session with no commit refuses and names `canon session commit`; canon does not seal, upload or index: `pack seal` runs on the directories

`canon registry export --format relations-seed --registry <DIR> --out <PATH> [--parquet] [--schema-out <FILE>]`

Each committed directed fact contributes one row, sorted by relation, subject ID, object ID, relation ID and qualified tie breakers. The report pins the registry content hash including the relation sidecar. CSV and Parquet retain raw references, resolved endpoint IDs, registry and type references, direction, validity, source, outcome and closure. Missing provenance is empty. A foreign registry unavailable to the export has binding `unbound_registry`. Identity redirects resolve within a registry and grain. Dated succession keeps its own ID. A collapsed edge raises `relation_self_loop` before output. A cycle allowance only applies to longer cycles.

For a reviewed change, include `reviewer`, `evidence_ids` and `reason` on each line. Use `registry correct --expect-base <HASH> --from <FILE> --bump patch --dry-run` with the current registry identity hash. Repeat without `--dry-run` to apply the same batch.

- `set_identity_policy` stores `policy` in registry.json. Use null to retire it. The version is `canon.registry.identity_policy.v1`. Dimensions declare `unique: true` or disjoint groups of equivalent strings and an optional `ignored` list. Projections select an exact rule ID, with optional excluded inputs. Structured projections address row fields by JSON pointer. Delimited projections specify delimiter, escape, allowed widths and zero-based slots. Validate all retained and proposed rows together. Missing or malformed projected values refuse the write. Explicit exclusions remain binding after retirement.
- `split` with `partitions` retains a nonempty original and allocates one ID per listed partition in order. Each partition lists inputs or namespace/value keys, and may select scoped relation endpoints by relation ID or unique edge key. The correction records original and replacement facts and one exclusion per unordered pair, including siblings.
- `repair_relation_loops` accepts `relation_ids` for reviewed collapsed facts. The preview and correction include each removed fact and original line number.

`canon registry export --format link-evidence (--registry <DIR>|--registries <MAP>) --from <A> --to <B> [--out <FILE>] [--emit json|summary | --json]`
- answers "how are these two linked?" from the registry directory alone (no session directory is read); `A` and `B` are an exact surface, `key:<namespace>:<value>` or a canonical id
- `canon_registry_link_evidence.v0`: `chain[{from, to, hop: identity|relation, relation, outcome_ref, closure_hash}]`, the shortest chain over committed outcomes only: alias and key entries and superseded-id aliases are identity hops, `relations.jsonl` lines are relation hops (never reported as identity); ties break by canonical id order
- a hop whose entry predates sessions has `closure_hash: null, reason: no_session_authority`; no chain is `chain: null, reason: no_committed_chain` (exit 0), with `unresolved` naming an endpoint no registry holds
- with `--registries` every mapped registry is searched in kind-name order, ids read `<registry id>:<canonical id>`, each hop names its registry, and the search leaves a registry only along a relation whose object is another registry's id; an identity hop never crosses a registry; with `--registry` alone a relation that names an id outside it adds a `note` pointing at `--registries`

`canon registry correct --registry <DIR> --from <CORRECTIONS.jsonl> (--next-version <VER>|--bump patch|minor|major) [--rules <RULES.yaml>] [--expect-base <HASH>] [--dry-run] [--emit json|summary | --json]`
- merges two canonical IDs as a reviewed registry version: each line is `{"op":"merge","survivor","retired","reviewer":"human:<name>","evidence_ids":[...],"reason","source"}`; canon never generates or applies a merge on its own
- refuses (writing nothing) unless both ids exist with one `canonical_type`, `reviewer` starts with `human:` and `evidence_ids` is non-empty; refuses a merge across a recorded cannot-link between the two ids, and with `--rules` a merge of ids carrying different values of an authoritative single-valued key (naming both); without `--rules` the output says `key_check: not_run`
- re-points every alias and key alias (rule_id kept; the entry gains `correction` beside its original `session_authority`), relations and memory that name the retired id (a relation that becomes self-referential is dropped and reported), and writes the retired id (and its `cmdrvl:<ID>` form when present) as a `SUPERSEDED_ID_ALIAS` of the survivor, so exact lookup of the retired id resolves to the survivor and shows that rule_id
- appends one line per correction to `corrections.jsonl` (full correction, versions, changed-file hashes, `outcome_ref`, `closure_hash`); the closure is the blake3 of the canonical correction as the reviewer wrote it, so one correction has one closure wherever applied, and the same closure is stamped on the `SUPERSEDED_ID_ALIAS` entry; `registry lint` checks every retired id has no canonical entry, exactly one `SUPERSEDED_ID_ALIAS`, and is not shadowed by an earlier entry; `registry next-id` never mints a retired id again
- the output carries `base`, `new` and `changed_files` as `registry identity` defines them; `--expect-base` refuses `base_moved`; `--dry-run` writes nothing; rerunning an applied file is `already_applied` with no writes; a lint failure after the write restores every file
- `registry export --format search-index` classes the retired id as `alias_kind` `superseded-id` and keeps it out of the full-text and ranked material, so only an exact hit finds it; detach and split are separate corrections (bd-vdcw.53)

`canon registry correct` also applies three more reviewer-written ops from the same corrections file (same rules as merge: human reviewer, non-empty `evidence_ids`, a new registry version, `--dry-run`, `--expect-base`, `already_applied`, lint restore, an appended `corrections.jsonl` line carrying its own `outcome_ref` and `closure_hash`):
- `{"op":"detach","canonical_id","inputs":[...],"keys":[{"namespace","value"}]}` removes the named alias and key entries from the id and writes each as a cannot-link against the id in registry memory (`surface:<input>` or `<namespace>:<value>` versus the id), so the next session does not re-attach it; the spelling is unresolved until a session resolves it again; detaching the last entry is refused (retire the id with a merge); the correction line records each removed entry's `outcome_ref` and `closure_hash`
- `{"op":"split","canonical_id","move":{"inputs":[...],"keys":[...]}}` mints one new id in the old id's scheme (same prefix and width, past the highest id ever used, retired ids included), moves the listed entries to it (each keeps its `session_authority` and gains a `correction` object), writes a cannot-link between the old and new ids, and leaves relations on the old id, reported as `relations_left_on_old_id`; an empty move list, moving every entry, or naming an entry the id does not have is refused
- `{"op":"remove_cannot_link","left","right"}` is the only way a cannot-link leaves registry memory; a pair memory does not hold is refused
- Session commit checks the proposed mappings and cannot-links together before writing. A conflict between two spellings of one incumbent stays in the solve for review. A registry anchor with no observations supplies context for solve only. Both lint profiles report stored exclusions that resolve to one ID.
- `{"op":"supersede","superseded","successor","succession":"merged_into","effective_date":"YYYY-MM-DD","inputs":[...]}` records succession (bd-rgjo): both ids stay, the old id keeps its own keys and names and every lookup of it answers its own id with `succession {superseded_by, chain, succession, effective_date}`; each listed spelling moves to the successor (or, when it is an alias of neither entity, as after `standalone.split_shared_names`, is written as a new alias of the successor carrying this correction's closure, placed in a file that already holds spellings, never a key file), so a shared name resolves to the active holder only; a name an earlier supersede placed on the superseded id (carrying the supersede correction mark) moves to the successor in the same correction without being listed, the superseded id's own original spellings staying unless listed; a cannot-link between the two ids is written to registry memory; refused without a human reviewer, evidence ids, a real calendar date or a listed succession kind, for an unknown id, an already superseded id, a cycle, or a spelling a third id holds; `registry lint` reports `succession_id_missing`, `succession_repeated` and `succession_cycle`; a dated succession is never inferred
- nothing here is automatic: no registry file changes without a corrections line, whatever evidence a session holds; `corrections.jsonl` is append-only

`canon session derive <SESSION> [--profile <PROFILE.yaml> | --builtin-profile organization-name-review] [--strategy <STRATEGY.yaml>] [--no-registry-candidates] [--emit json|summary] | canon session derive --show-profile organization-name-review`
- Derive validates its generated assertions as one batch before publishing evidence. An invalid generated record returns `E_ENTITY_ARTIFACT_CONTRACT` with the rejection count, first failing line and path to the generated assertions. The evidence generation stays intact. Direct `session assert` continues to report per-row rejections.
- `--show-profile organization-name-review` prints one `canon.entity.session.profile-example.v1` JSON object with `profile`, `profile_yaml` and `observations_jsonl` without a session or registry. The explicit built-in selector uses the same YAML for derive. Omit both profile selectors for the default name profile. `--profile` continues to read a file.
- declared normalization steps `strip_footnote_marks` and `strip_security_tail` are terminal-only and table-driven: they record `footnote_marks` or `security_tail:<descriptor>` and retain a removed security tail as view metadata. Terminal footnote symbols include `@`, `&` and `<`. A terminal `+` requires a preceding footnote marker or an attached recognized legal form. A bare debt tranche requires a complete recognized debt phrase directly after a recognized legal form. Meaningful fragments such as `Beta+`, `Fund III`, `Class A` without a complete instrument phrase, `Series 2021-1 Trust`, and unseparated `Warrants Capital Partners LLC` remain intact
- Canon as one more evidence producer: the observations become a rows file inside the session (`derive-work/`; columns `obs_id`, `source_row_id`, `surface`, `entity_type`, each key namespace, each attribute, `context_<name>`), the existing prepare, index, block and evidence stages run on it with the caller's profile and strategy (no blocking or scoring is reimplemented), and every hit is appended through the assert path, `asserted_by` `canon:<namespace>:<operator_id>@<profile hash>`; same observations, profile and strategy add no new records
- mapping: `exact_view` becomes `name_equivalent` (`basis.steps` lists the view's normalisation steps from the profile, with both normalised values); `preserve_legal_form` retains the recognized legal-form token and adds the applied `legal_form:<canonical>` step (for example `legal_form:inc`) to that basis; `preserve_legal_form_with_bare` is a separately declared step that maps a bare name to exactly one unprotected trailing form, records `legal_form:bare_equivalence`, and refuses an ambiguous bucket with multiple forms; `anchor_match` and `isin_cusip_arithmetic` become `same_key` (namespace in basis); `anchor_conflict`, `attribute_conflict` and `protected_token_conflict` become `distinct` (`authoritative_incompatibility`); `string_similarity`, `tfidf_cosine`, `two_token_reversal` and `token_overlap` become `name_similar`, `date_transposed_digits` becomes `value_similar`: stored and shown, never counted toward tier A or B
- a record names the lowest obs_id of each surface and carries `basis.applies_to: surface`, so solve counts the lineages and origins of every observation of both nodes; an exact bucket of surfaces under a declared `exact_view` becomes a star of `name_equivalent` records around its lowest observation
- attribute agreement (bd-vdcw.15): `numeric_within_tolerance` (`field`, `absolute`, optional `relative_bps`; scaled integers), `date_exact` (ISO dates) and `categorical_match` are executed by `entity run` and by derive over a declared `field` (a normalized view or anchor of the profile); derive records ONE `attribute_agreement` per pair (`basis.fields`, and `basis.attributes[{field, operator, left_value, right_value, tolerance}]`), never one per attribute; a value that does not parse is not agreement, a malformed tolerance is a profile error; the default hit score is 2,500 units; candidates for an attribute-only pair come from an exact `composite_key` blocking view over the attribute views
- Candidate-only contextual blocking is available through an explicit `context_key` operator. Declare normalized `views` for every part of the scoped tuple and a `max_bucket_size` of at least two. Missing and placeholder tuple parts are skipped. An oversized bucket is counted and skipped before pairing. Eligible tuple sizes are charged to the shared candidate budget before expansion. A pair reached only by contextual blocking can still produce cannot-link hits, and produces zero support hits. Session derive records a same-type `context_candidate` with the matched tuple and observation endpoints. Solve can surface it in `session frontier --include-candidates` after checking constraints. Its evidence kind is `context_only` and it carries zero acceptance authority. Derive reports each contextual operator's yield, skipped buckets, and missing or placeholder surfaces in `context_retrieval`.
- An explicit `same_slot` operator can opt into ancestry with `params.origin_policy: independent_ancestry`. Known ancestry takes precedence over lineage. Explicit unknown ancestry cannot support independent slot claims. A row with lineage and no ancestry uses its lineage. Overlapping origins in the same slot are counted together. For a pair with an ancestry-aware `same_slot` assertion, attribute agreement excludes the fields that produced the shared slot. Profiles that omit `origin_policy` use the existing lineage comparison.
- person and trust names (bd-vdcw.26): a normalized view with the `person_name` operator turns on the name stage in derive. Observations are classified (declared `entity_type` wins; `unknown` gets table-driven cues: legal form -> org, trust cues -> trust, a lone legal form or generational suffix -> fragment; otherwise it stays unknown), fragments are rejected and listed, people (declared `person`) compare on parsed given/middle/family/suffix with the same family and given name: equivalent after listed `person:*` steps (`person:middle_absent` for a missing middle), `name_similar` for an initial against a full middle name, `distinct` (authoritative_incompatibility) for two present and different suffixes, nothing for one absent; generic name hits between people are deferred to it; `names.trust_relations` reports a trust naming a person (`trust_of`); derive writes it as `related` evidence when the two observations are declared `trust` and `person` or share one declared type (`names.trust_relations_written`), and only reports it otherwise, because solve refuses evidence between any other two types. The output carries `names` only when the mode is on
- `attribute_conflict` with `params.scoped` takes a `canon.session.scoped_conflict.v1` JSON string. It groups original observations by declared fields and applies all filters to both rows. Independent origins and overlapping instants or half-open windows of equal precision are required. Declared disjoint groups and inclusive minimum differences in basis points produce distinct evidence. Missing data and uncertain comparisons contribute no positive evidence. A comparison budget overrun refuses the derivation.
- party grains (bd-a1h6): `person`, `org`, `trust`, `fund`, `spe` are party kinds (`src/entity/session/party.rs`), handled like place grains: two of them never share a node; `related` evidence with `trust_of`, `sponsors`, `guarantees`, `manages`, `controls` or `subsidiary_of` crosses them only along the module's (relation, subject, object) triples; any other evidence between two party grains is a `grain_mismatch` contradiction, not a refusal. Commit writes the five new relations under vocabulary `canon.entity.session.party_relations` with their own package digest, so the engine relation digest is unchanged; `subsidiary_of` disallows cycles; a declared role cannot reuse a party relation name
- A cited `related` assertion with `basis.relation: issued_by` names the instrument as `basis.subject` and the issuer as an organization. The solve retains both identities and the directed edge. Reversed or incompatible grains refuse before publication. Commit uses the separate `canon.entity.session.issuance` vocabulary and writes the relation when the later endpoint commits.
- fund series (bd-a1h6): a normalized view with the `fund_series` operator (in the default derive profile) makes derive read a trailing series number (Roman I to CCCXCIX in standard spelling, or one to four digits) after any legal form, and write `distinct` with `basis.rule: distinct_fund_series`, `basis.authority: authoritative_incompatibility` between two names of one declared type with the same stem and different series; `person` and `trust` observations are skipped; a name without a series claims nothing; a stem with more than 200 names of one type is not compared and is listed in `stems_not_compared`; output `fund_series.{names_with_series, distinct_records, stems_not_compared}`
- registry candidates (day two): the rows file also carries the aliases of the registries the session maps as rows marked `origin: registry` (row id `registry:alias:<input>`, the id's key aliases as columns; the profile must list `origin` in `prepare.provenance_fields`). Block treats such a surface as a candidate for a session surface and never as a query or a pair of its own: no registry-to-registry candidate is generated or scored (the output reports `registry_candidates.registry_registry_pairs_scored`, measured from the candidate file), and an exact bucket is lifted to session-to-member edges only. A hit between a session surface and a registry row is evidence with the registry endpoint form (`registry:alias:<input>`; `registry:<id>` for a shared key), so an `exact_view` hit equal under the rule table's `incumbent_attach.name_equivalent_steps` attaches the spelling to the incumbent. `--no-registry-candidates` turns this off. `records_digest` is the hash of the sorted assertion lines: the same cut gives the same digest whatever else the registry holds
- observations the prepare stage rejects (an unnormalisable surface) are reported by obs_id and skipped; a profile operator derive would silently ignore is refused by name; the relation-hint lane the profile validator requires is reported as `relation_hints_not_executed`; hits between different entity types are counted, not recorded; the profile must list `source_row_id` in `prepare.provenance_fields`

`canon registry check-id <ID> [--registry <DIR> | --registries <MAP_YAML>] [--emit json|summary | --json]`
- verifies an agent-friendly id (`<kind>_` plus a 10-symbol body and 2 check symbols) before any lookup; every single-symbol substitution and adjacent swap is refused
- refuses a bad id with `E_BAD_ID` and `detail.reason` of `bad_length`, `bad_symbol`, `unknown_kind` or `bad_check`; upper-case input is checked as its lower-case form
- a good id returns `canon_registry_check_id.v0` `{kind, id, resolves_to, label}`; an optional `~label` is compared with the entity's aliases and a difference is `label: mismatch`, never a refusal
- is read-only

`canon registry next-id [PREFIX] --registry <DIR> [--zero-pad <N>] [--emit plain|json | --json]`
- inspects existing `canonical_id` values in all root mapping files and suggests the next `<PREFIX>-<number>` ID
- is read-only; it does not write registry files or mutate the derived SQLite index
- uses `registry.json.default_id_scheme` when `PREFIX` is omitted; without either source, refuses with recovery guidance
- treats non-numeric in-namespace canonical IDs as malformed registry state instead of skipping them
- emits plain text by default (`<PREFIX>-<zero-padded-number>`) or `canon_registry_next_id.v0` JSON
- exits `0` when an ID is suggested, `2` on refusal

`canon registry add-entry --registry <DIR> --alias-file <FILE> --canonical-id <ID> --input <INPUT> --rule-id <RULE> [--canonical-type <TYPE>] [--scope DIMENSION=VALUE]... [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]`
- appends one exact alias entry to an existing root-level mapping file; `--alias-file` cannot point into a subdirectory and cannot be `registry.json` or `_build.json`
- requires `--input` to be non-empty and already ASCII-trimmed; the lookup key written is exactly that value
- refuses duplicate unscoped inputs or duplicate inputs in the same scope because first-match precedence would make the new entry ambiguous or shadowed
- optional repeatable `--scope DIMENSION=VALUE` writes scoped alias metadata; `deal=...` is accepted as the dataset scope dimension for deal-scoped registries
- infers `--canonical-type` only when the canonical ID already exists with exactly one type; new canonical IDs require an explicit type
- defaults to a patch semver bump when `--next-version` is absent; use `--next-version` for calendar or other non-numeric versions
- updates `registry.json.version` and `registry.json.entry_count`, runs standard lint by default, and restores the original files if lint reports errors
- emits `canon_registry_add_entry.v0` JSON by default; `--emit plain` prints a one-line shell-oriented receipt
- exits `0` on accepted write, `2` on refusal

`canon registry add-entries --registry <DIR> --from <FILE.jsonl> [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]`
- attaches a JSONL batch of exact aliases to canonical IDs that already exist in the local registry; each line has `canonical_id`, `alias_file`, `input`, and `rule_id`
- infers each incumbent's canonical type from the existing mapping and refuses unknown IDs, cross-incumbent alias collisions, duplicate inputs, malformed lines, or missing alias files before writing anything
- aliases already owned by the requested ID are idempotent skips; new aliases share one registry version bump, one entry-count update, and one linted atomic write
- emits `canon_registry_add_entries.v0` with `attached[]`, `skipped[]`, registry version/counts, and touched files; `--emit plain` prints attached input-to-ID pairs
- exits `0` when the batch is attached or is already present, `2` on refusal

`canon registry mint --registry <DIR> [--canonical-id <ID> | --prefix <PREFIX>] --canonical-type <TYPE> --with-alias <FILE=INPUT:RULE_ID>... [--scope DIMENSION=VALUE]... [--bump patch|minor|major | --next-version <VER>] [--no-lint] [--emit json|plain | --json]`
- creates one self-authored canonical ID with one or more starting exact aliases in a single versioned write
- accepts either an explicit `--canonical-id` or an allocation prefix; when both are omitted, allocation uses `registry.json.default_id_scheme`
- requires at least one `--with-alias`; each alias target file must already exist at the registry root
- optional repeatable `--scope DIMENSION=VALUE` applies the same scoped metadata to every minted alias; scoped lookup must pass the matching scope to resolve it
- parses each alias at the first `=` and the last `:`, so alias inputs may contain colons when quoted by the shell
- applies one version bump and one `entry_count` increment covering all added aliases, then runs the same standard lint gate as `add-entry` unless `--no-lint` is set
- emits `canon_registry_mint.v0` JSON by default; `--emit plain` prints only the minted canonical ID
- exits `0` on accepted write, `2` on refusal

`canon registry default-id-scheme --registry <DIR> --prefix <PREFIX> [--zero-pad <N>] [--strict] [--bump patch|minor|major | --next-version <VER>] [--emit json|plain | --json]`
- persists the registry's default self-authored ID convention in `registry.json.default_id_scheme`
- validates prefixes as uppercase ASCII letters/digits starting with a letter; default `--zero-pad` is `3`, with allowed range `1..=20`
- is metadata-only: it writes `registry.json` and does not change mapping entries, `_build.json`, or `_index.sqlite`
- warns about existing in-namespace canonical IDs that do not conform; `--strict` turns those warnings into a refusal
- defaults to a patch semver bump when `--next-version` is absent
- emits `canon_registry_default_id_scheme.v0` JSON by default; `--emit plain` prints `<PREFIX>-<zero_pad>`
- exits `0` on accepted write, `2` on refusal

`canon registry scope-policy --registry <DIR> (--optional-dimension <DIM>... | --remove-dimension <DIM>...) [--bump patch|minor|major | --next-version <VER>] [--emit json|plain | --json]`
- writes `registry.json.scope_policy.optional_dimensions` (supported: `role`) as a new registry version; no mapping entry changes
- `role` is a core scope dimension (`--scope role=R`); a role is scope context for exact lookup, never an identity or a registry
- for a listed dimension a bare lookup resolves only unscoped entries and a scoped lookup returns the entry scoped exactly so, else the unscoped entry; other dimensions and registries without the policy keep `E_SCOPE_REQUIRED` and exact scope matching
- `registry lint` reports `scope_collision` when one input maps to two ids under the same scope; unscoped duplicates across mapping files keep file-precedence resolution and the `shadowed_input` warning
- A `single_valued: true` key can declare `unless_shared_key` naming a different authoritative key. Only waive its `key_conflict` when every observation carrying the constrained key in the component has the same nonempty normalized witness value. Other vetoes and evidence tiers still apply. Solve records `key_pairings` for accepted clusters and commit retains the witness on new key aliases under `session_authority.shared_key`. Attaching a different value to an incumbent requires matching retained pairings. Omitting the option preserves prior hashes and output.
- rules `standalone.split_shared_names: true`: one spelling under different authoritative single-valued keys is one node per key; solve reports `shared_names`, commit writes the spelling as an alias of none of them and lists each with its keys and ids; off by default, `key_conflict` unchanged
- rules `roles: {<role>: <relation>}`: an observation whose `context.role` is a declared role yields that relation to the object its context names, as the built-in roles (`sponsor`, `guarantor`, `borrower`, `trustee`) do; solve marks it `declared_role`, commit writes it under vocabulary `canon.entity.session.declared_roles`; a built-in role or relation name cannot be redeclared
- lookups against a registry with the policy report `matched_scope` (`role=R` or `unscoped`) on each mapping
- session commit writes a role-scoped alias (`asserted_alias` with `basis.scope {role}` and `basis.subject`) as an entry scoped `role=R` on the unit's id and refuses with `scope_policy_missing` for a registry without the policy; solve reports `units` and `scoped_aliases`
- exits `0` on accepted write, `2` on refusal

`canon registry diff --old <OLD_REGISTRY> --new <NEW_REGISTRY> [--emit json|summary | --json]`
- compares two versions of the same registry id
- emits `canon_registry_diff.v0` JSON or a human-readable summary line
- exits `0` on successful comparison, `2` on refusal

`canon registry audit <SEED> --registry <REGISTRY> --column <COLUMN> [--emit json|summary | --json] [--max-rows <N>] [--max-bytes <N>]`
- audits a seed corpus against a registry using the same dedup + exact-match semantics as normal resolution
- emits `canon_registry_audit.v0` JSON with `resolved`, `unresolved`, `canonical_targets`, and `rule_hits`, or a human-readable summary line
- exits `0` on successful audit, `2` on refusal
- does not change the normal `canon.v0` output contract or witness semantics for the primary resolution path

`canon registry lint <REGISTRY> [--profile standard|org|strategy|auto] [--emit json|summary | --json]`
- validates a registry directory without mutating lookup indexes, mappings, strategy entries, or profile-specific entity sidecars
- emits `canon_registry_lint.v0` with severity-tagged findings, counts by category, registry provenance, and next-command guidance
- `standard` checks `registry.json`, mapping-file parseability, duplicate/shadowed inputs, stale `entry_count`, empty required mapping fields, and lookup-index rebuild eligibility
- `strategy` checks `_strategy` entries, recomputed `schema_fingerprint`, proof hash/reference presence, duplicate `(schema_fingerprint, skill_hash)` keys, stale `entry_count`, and script metadata completeness
- `org` checks alias files, trusted-anchor sidecars, escrow sidecars, lookup/escrow snapshot-hash inputs, malformed records, and conflicting aliases/anchors/escrow records
- `auto` chooses `strategy` when `_strategy/` exists, `org` when entity sidecars exist, and `standard` otherwise
- exits `0` when the lint report is emitted, even if findings are present; exits `2` only on refusal

### Strategy registry subcommands

`canon strategy` extends the same registry discipline to deterministic script reuse. It resolves a typed strategy key plus skill hash to a frozen script pointer; it does not execute scripts. Strategy entries use `entry_schema_version: "canon_strategy_entry.v1"`, a typed `key` (`schema` or `task`), `grade` (`operator-attested` or `proof-attested`), and `status` (`active` or `deprecated`). Legacy schema/proof entries load as schema-keyed, proof-attested, active entries.

`canon strategy profile <INPUT> [--emit json|summary] [--max-rows <N>] [--max-bytes <N>]`
- reads CSV, TSV, JSONL, or NDJSON rows using the same format detection and max-limit refusal patterns as the normal identifier path
- emits `canon_strategy_profile.v0`
- sorts canonicalized top-level columns deterministically by name
- records primitive type labels, exact distinct cardinalities, value/null/empty/missing/non-scalar counts, raw input byte count, raw input BLAKE3 hash, schema fingerprint, and profile content hash
- emits a top-level `columns` array that can be passed directly to `canon strategy resolve --schema` or `canon strategy register --schema`
- exits `0` on successful profiling and `2` on refusal

`canon strategy audit --schema <PROFILE.json> --script <SCRIPT> --suite <DIR> [--emit json|summary]`
- parses the same schema/profile shape accepted by `resolve` and `register`
- hashes the script bytes, schema shape, and fixture suite inputs/expected outputs
- reads `<DIR>/manifest.json` with `suite_id`, optional `version`, optional `repeatability_runs`, and fixtures containing `id`, `input`, `expected_stdout`, and optional `expected_exit_code`
- executes the script once per fixture with fixture input bytes on stdin, compares stdout and exit code to expected outputs, then repeats the run to refuse nondeterministic output
- emits `canon_strategy_audit.v0` with script hash, schema fingerprint, suite hash, deterministic output hash, fixture pass/fail metrics, and a gate decision
- a passing artifact includes `passed: true`, `decision: "PROCEED"`, `sealed: true`, `status: "PASS"`, and `result: "SUCCESS"` so the same artifact can satisfy `strategy register`'s `--verify`, `--assess`, and `--airlock` gates
- exits `0` when all deterministic fixture checks pass, `1` when deterministic fixture checks fail, and `2` on refusal
- refuses malformed suites or nondeterministic script outputs with structured refusal envelopes

`canon strategy resolve --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> [--emit json|summary]`
- reads `registry.json` and `_strategy/*.json` entries from a local versioned registry
- hashes `--skill` with BLAKE3, unless `--skill-hash` is provided directly
- for `--schema`, parses a JSON schema/profile artifact with top-level `columns` or `fields`
- for `--task`, ASCII-trims the task and performs exact active-key lookup only; no fuzzy aliases, schema tiers, or normalization are applied
- emits `canon_strategy_resolve.v0`
- schema keys exit `0` for `EXACT` or `COMPATIBLE`, `1` for `PARTIAL` or `UNRESOLVED`, and `2` on refusal
- task keys exit `0` for `EXACT`, `1` for `UNRESOLVED`, and `2` on refusal; `COMPATIBLE` and `PARTIAL` are not task outcomes

Schema resolution tiers:
- `EXACT`: identical column names, types, and cardinalities for the same skill hash; run the frozen script
- `COMPATIBLE`: identical column names and types but different cardinalities; run the frozen script
- `PARTIAL`: overlapping columns with missing, extra, or type-changed fields; escalate for rewrite
- `UNRESOLVED`: no same-skill schema overlap; author a new script, gate it, then register it

`canon strategy register --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --script <SCRIPT> --script-id <ID> --language <LANG> --grade operator-attested|proof-attested --next-version <VER> [--operator <ID> --reason <TEXT> --attested-at <RFC3339>] [--verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json>] [--rule-id <RULE>] [--emit json|summary] [--no-witness]`
- refuses unless `--next-version` differs from `registry.json`
- refuses duplicate active typed keys; deprecated entries are preserved but ignored by active resolution
- `operator-attested` requires `--operator`, single-line `--reason`, timestamp, skill/script hashes, and records an operator attestation hash; it does not require verify/assess/airlock
- `proof-attested` requires verify status `PASS`/`PASSED`/`SUCCESS` or `passed:true`, assess decision `PROCEED`, and airlock status `PASS`/`PASSED`/`SEALED`/`SUCCESS` or `sealed:true`
- appends a registry entry under `_strategy/entries.json`, records BLAKE3 hashes for schema or task, skill/script bytes, attestation/proof artifacts, and updates `registry.json` version + entry_count
- emits a deterministic mutation receipt with operation, before/after version, before/after registry hash, typed key, grade/status, script hash, source file, entry order, and next-command hints
- appends a witness record for successful mutations unless `--no-witness` is passed; witness records contain receipt/provenance hashes, not raw script bytes or secrets

Strategy registries are local artifacts. No remote provider calls happen during `profile`, `resolve`, `register`, or `diff`.

`canon strategy update --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --script <SCRIPT> --script-id <ID> --language <LANG> --next-version <VER> [--operator <ID> --reason <TEXT> --attested-at <RFC3339>] [--verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json>] [--emit json|summary] [--no-witness]`
- updates exactly one active entry in place, preserving key identity and registry history
- operator-attested updates refresh operator attestation provenance; proof-attested updates require fresh proof artifacts
- emits the same mutation receipt and witness behavior as register

`canon strategy deprecate --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --operator <ID> --reason <TEXT> --next-version <VER> [--attested-at <RFC3339>] [--emit json|summary] [--no-witness]`
- marks exactly one active entry `deprecated` and records deprecation provenance
- never physically deletes registry entries
- active resolution ignores deprecated entries; `explain` still shows them as ignored history
- emits the same mutation receipt and witness behavior as register

`canon strategy promote --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> --verify <VERIFY.json> --assess <ASSESS.json> --airlock <AIRLOCK.json> --next-version <VER> [--emit json|summary] [--no-witness]`
- promotes exactly one active operator-attested entry to proof-attested by attaching proof references
- refuses already proof-attested entries or invalid proof artifacts
- emits the same mutation receipt and witness behavior as register

`canon strategy list --registry <REGISTRY> [--key-type schema|task] [--grade operator-attested|proof-attested] [--status active|deprecated] [--emit json|summary]`
- emits `canon_strategy_list.v0` with typed key, skill hash, grade, status, script metadata, provenance summary, source file, and entry order
- is read-only and does not append witness records

`canon strategy explain --registry <REGISTRY> (--schema <SCHEMA.json>|--task <TASK>) --skill <SKILL.md>|--skill-hash <HASH> [--emit json|summary]`
- emits `canon_strategy_explain.v0` describing the active entry, ignored deprecated entries, and the next command for resolve or register
- is read-only and does not append witness records

`canon strategy diff --old <OLD_REGISTRY> --new <NEW_REGISTRY> [--emit json|summary | --json]`
- compares two strategy registry versions with the same registry id
- emits `canon_strategy_diff.v0`
- keys effective entries by typed key plus skill hash
- reports `added`, `removed`, `changed`, and `unchanged` entries
- classifies changes by script id/path/language/content hash, proof hashes, operator attestation hash, schema shape, grade, status, typed key shape, and rule id
- resolves duplicate keys deterministically by filename-sorted, entry-order precedence; shadowed duplicates do not affect the effective diff
- exits `0` on successful comparison and `2` on refusal

### Entity workbench subcommands

`canon entity` is the native evidence-to-registry workbench. It is not the core
lookup path and it does not change `canon.v0` exact-match semantics.

- **Cluster mode**: `canon entity run` groups profiled observations inside one
  corpus through prepare, index, block, evidence, solve, audit, review, and
  promotion artifacts.
- **Link mode**: `canon entity link <REFERENCE> <TARGET> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--suite <DIR>] [--gold <GOLD.jsonl>] [--write-back] [--emit json|summary] [--cache-mode enabled|disabled] [--max-candidates <N>] [--max-rows <N>] [--max-bytes <N>] [--no-witness]`
  aligns two row sets through the same typed request and artifact path as
  project mode. It is not a public `edge` alias, does not bypass
  evidence/audit/review, and emits `canon_entity_link.v1` with deterministic
  `canon_entity_link_decisions.v1`, `canon_entity_link_observation_surface_bindings.v1`,
  a hash-bound `profile_source`, and any published assignment-alignment
  artifacts marked as nonidentity relation hints rather than issuer/entity
  identity.
  `--write-back` is accepted by the parser only as a structured handoff: the
  active v1 public path refuses it before work-dir or registry mutation until
  transactional registry publication is available through review/promote/apply.

  `--profile` and `--work-dir` stay bracketed where this document mirrors
  generated Clap help/operator usage because the parser emits a structured
  `E_ENTITY_INPUT_CONTRACT` refusal when either is omitted. Successful link
  execution requires both flags, and omission performs no writes.

`canon entity calibrate sweep <RESULT|EVIDENCE> --gold <GOLD.jsonl> --strategy <STRATEGY.yaml> [--emit json|summary]`
- compiles a read-only threshold-selection report for entity workbench scored
  pairs; it emits `canon.entity.calibrate_sweep.v0`
- derives a deterministic grid from observed integer score distributions for
  `backbone_score_min`, `attach_score_min`, `abstain_margin`,
  `match_threshold`, and `ambiguity_gap`; axes use exact observed breakpoints
  and deterministic thinning when an axis exceeds the documented cap
- emits one truth-space row per threshold tuple with auto-accept, escrow,
  precision, recall, and critical-false-merge metrics in integer basis points
  or exact counts; artifacts contain no floating-point rates
- uses frozen `canon.entity.quality.v1` gates: precision `>= 9950` bps, recall
  `>= 9800` bps, and critical false merges `== 0`; callers cannot override
  thresholds or waive gates
- recommends the tuple with maximum auto-accept among gate-passing rows, with a
  deterministic strictest-threshold tie-break; if no tuple passes, emits
  `recommendation.status: blocked` and selects no fallback tuple
- includes only a proposed YAML threshold fragment for manual operator
  application; the command has zero authority to mutate strategies, registries,
  work directories, witness ledgers, or project files
- exits `0` for a valid report, including a blocked recommendation, and exits
  `2` for malformed strategy/gold/result inputs or gold pairs absent from the
  scored result artifact

`canon entity calibrate em <EVIDENCE.jsonl> --strategy <STRATEGY.yaml> [--emit json|summary]`
- compiles a read-only unsupervised support-weight suggestion report from
  already-materialized entity evidence; it emits `canon.entity.calibrate_em.v0`
- collapses per-pair support-lane evidence into deterministic agreement-pattern
  counts before iteration, then runs fixed-cap Fellegi-Sunter EM using
  integer-scaled probabilities and deterministic operator ordering
- reports per-operator m/u probabilities, log-odds-derived integer support
  scores on the entity/namekit 10,000-unit scale, convergence diagnostics, and
  typed warnings; constant, zero-cell, or non-converged operators receive no
  proposed weight
- emits a proposed `support_scores` YAML fragment for operator review only; it
  never mutates strategy files, registries, work directories, or witness ledgers
- exits `0` for a valid report, including a blocked recommendation, and exits
  `2` for malformed evidence/strategy inputs or sealed acceptance/holdout paths

`canon entity prepare <ROWS> --profile <PROFILE> --registry <REGISTRY> --work-dir <DIR>`
- validates the profile, registry snapshot, and source rows
- writes prepared surfaces and profile firewall artifacts under the work
  directory
- emits `canon_entity_prepare.v1`-family artifacts and refuses malformed profile
  or stale registry inputs before downstream stages run

`canon entity index build <ROWS> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--emit json|summary]`
- builds deterministic local index artifacts for candidate generation
- records profile, strategy, registry, and source hashes for cache correctness
- records native cache receipts as `canon_entity_index_cache_receipt.v0`;
  `canon entity run` and `canon entity link` expose
  `--cache-mode enabled|disabled` and default to `enabled`
- a genuine warm hit requires an enabled reusable receipt and reports
  `cache_enabled` with status `hit`, while disabled cache mode bypasses reuse,
  writes a non-reusable
  `cache_disabled` receipt, and reports status `bypassed`
- hashes the complete cache bundle in the receipt: index artifact, cache key,
  postings, and diagnostics bytes
- binds cache receipts to the native index stage, refuses stale/tampered bundles
  or invalid mode/status/reusable triples before reuse, and preserves semantic
  output parity between enabled and disabled cache modes

`canon entity block <ROWS> [--profile <PROFILE>] --strategy <YAML> --registry <REGISTRY> [--work-dir <DIR>] [--emit jsonl|summary]`
- emits bounded candidate neighborhoods from configured blocking operators
- preserves candidate-budget diagnostics and refuses over-budget runs before
  writing partial candidate artifacts

`canon entity block preflight <ROWS> --profile <PROFILE> --strategy <YAML> [--sample-pct <N>] [--work-dir <DIR>] [--emit json|summary]`
- estimates candidate cardinality, marginal/cumulative per-operator counts, and
  largest block keys before running the block stage
- uses deterministic hash-mod row sampling only; `--sample-pct 100` is exact and
  must match the block-stage candidate diagnostics on the same rows/profile/strategy
- emits pass/tight/would-refuse budget verdicts against configured block/index
  budgets and writes nothing unless `--work-dir` is explicitly supplied, in which
  case it writes exactly one `block_preflight.json` artifact

`canon entity evidence <ROWS> [--profile <PROFILE>] --strategy <YAML> --candidates <JSONL> --registry <REGISTRY> [--work-dir <DIR>] [--emit jsonl|summary]`
- scores typed evidence for blocked candidate pairs
- preserves support, anti-merge, and relation-hint lanes separately
- relationship evidence is not equivalence evidence unless a separate
  profile-approved equality signal supports the merge

`canon entity solve <ROWS> [--profile <PROFILE>] --strategy <YAML> --evidence <JSONL> --registry <REGISTRY> [--work-dir <DIR>] [--emit json|summary]`
- solves deterministic same-entity assignments from evidence artifacts
- abstains into review or escrow on ambiguous, contradictory, stale, or
  insufficient evidence

`canon entity apply <RESULT.json> --rows <ROWS> --registry <REGISTRY> [--column <COL>] [--output <PATH>] [--work-dir <DIR>] [--require-full-resolution|--allow-partial-output] [--emit json|summary]`
- replays accepted assignments from a solve/run artifact onto input rows
- does not mutate the registry

### Entity review subcommands

`canon entity review export <RESULT.json> [--artifact queue|native-review] [--group-by signature] [--emit json|csv|html] [--include resolved|escrow|contradictions|all]`
- defaults to `--artifact queue`, preserving the existing queue/v1 and legacy
  review export behavior and `canon_entity_review_export.v0`
- `--artifact native-review` emits `canon_entity_native_review.v0` for native
  solve, run, or link artifacts; `--emit html` is valid only for this explicit
  native artifact path
- `--group-by signature` is valid only with `--artifact native-review` and
  carries deterministic evidence-signature groups as presentation data; it does
  not auto-accept, bypass member binding checks, or change patch semantics
- includes deterministic review IDs, source row IDs, observed names, anchors,
  incumbent overlaps, evidence scores, contradiction reasons, and proposed
  review actions
- `--include` filters to resolved/promotable entities, escrowed abstentions,
  contradiction records, or all reviewable items; default is `all`
- native review artifacts carry an artifact self-hash, run/policy/registry
  binding, and exact cluster/link mode context; candidate-free unmatched
  directional links carry `right_surface_id: null` and defer-only allowed actions
- native JSON and CSV exports are deterministic decision envelopes, native JSON
  may carry `group_decisions` that expand against the cited source review
  artifact, and native HTML is a static offline projection of that artifact

`canon entity review import <REVIEW.json|csv> (--registry <REGISTRY> --next-version <VER> | --session <SESSION_DIR> --reviewer <REVIEWER>) [--audit <AUDIT.json>] [--source-review <NATIVE_REVIEW.json>] [--emit json|summary]`
- without `--source-review`, imports the existing queue review decisions into
  alias, trusted-anchor, pending-escrow, and cannot-link sidecars, then bumps
  `registry.json` to `--next-version`
- with `--source-review <canon_entity_native_review.v0>`, treats the positional
  `<REVIEW>` file as native JSON/CSV decisions, expands JSON
  `group_decisions` against the source review artifact, and emits a typed
  `canon_entity_native_review_import.v0` patch receipt only; native import does
  not read or mutate the registry and does not consume `--audit` or
  `--next-version` beyond Clap-required compatibility
- default queue import uses the required `--registry` and `--next-version`
  arguments; session import takes its registry binding from the session
  manifest; `--audit` remains required for default alias/anchor promotion
  decisions
- default queue import refuses malformed decisions, duplicate review IDs, stale
  registry snapshots, alias overwrites, trusted-anchor conflicts, and unchanged
  or empty next versions; native import refuses malformed/duplicate decisions,
  source-review self-hash mismatches, stale or unknown evidence-signature group
  decisions, and exact mode-context mismatches
- default import emits `canon_entity_review_import.v0` with registry before/after
  hashes, write counts, and BLAKE3 proof hashes for review input, optional audit
  input, alias patch, anchor patch, and escrow patch

### Output modes

| `--emit` | stdout | Mapping artifact | Use case |
|----------|--------|------------------|----------|
| `json` (default) | JSON mapping object | IS stdout | Audit, pack, inspection |
| `csv` | Canonicalized CSV with `<col>__canon` appended | Written to `--map-out` if specified | Pipeline stage — feed directly to `rvl`, `verify`, etc. |

In `json` mode, `canon` is an artifact tool (always structured JSON on stdout). In `csv` mode, `canon` becomes a pipeline stage (file in, file out) with the mapping artifact as an optional sidecar.

Exit codes (core and report commands)
- `0`: success, such as RESOLVED, healthy report, or successful report/write
- `1`: domain outcome needs inspection, such as PARTIAL, UNRESOLVED, unhealthy contract health, or another command-specific failed gate
- `2`: REFUSAL / error

For core resolution, exit codes are the same in both emit modes. In `csv` mode, a PARTIAL result (exit 1) still writes the CSV — unresolved rows have an empty canonical column. The exit code tells you whether to trust it blindly or inspect.

Streams
- `--emit json`: single JSON object to stdout (including refusals — the `"outcome": "REFUSAL"` object IS the stdout output, same pattern as `rvl --json`).
- `--emit csv`: canonicalized CSV to stdout. On refusal (exit 2), no CSV is written to stdout; the refusal JSON object goes to stderr instead.
- stderr is always reserved for process-level warnings, witness failures, and (in csv mode only) refusals.

---

## Outcomes (exactly one)
1) RESOLVED
- every input value mapped to a canonical ID
- all mappings are deterministic with registry version recorded
- `summary.resolved > 0 && summary.unresolved == 0`

2) PARTIAL
- at least one input resolved AND at least one unresolved
- unresolved entries listed with reason
- resolved mappings are still valid — partial is not a failure, it's an honest report
- `summary.resolved > 0 && summary.unresolved > 0`

3) UNRESOLVED
- zero inputs could be mapped
- `summary.resolved == 0 && summary.unresolved > 0`
- this is distinct from REFUSAL — the tool operated correctly, it just found no matches in the registry

4) REFUSAL
- cannot operate (bad input, bad registry, missing column, etc.)

No other outcomes.

Workbench evaluation commands such as `canon entity calibrate sweep` and `canon
entity calibrate em` are report compilers rather than core lookup runs: a valid report
exits `0` even when its internal release claim or recommendation is blocked, and
a bad execution envelope, referenced artifact, evidence, strategy, or
gold/result calibration contract exits `2` with a structured refusal.

---

## Definitions (v0)
- **Input value**: the raw cell content in the specified column, after ASCII-trim
- **Canonical ID**: the resolved identifier from the registry
- **Canonical type**: the type/namespace of the canonical ID (e.g., `ticker`, `isin`, `entity_id`, `property_id`)
- **Rule ID**: the specific mapping rule that produced the match (e.g., `CUSIP_TO_TICKER`)
- **Registry**: a versioned directory of lookup data (see Registry Format below)
- **Deterministic match**: exact lookup in a versioned registry — same input + same registry version = same output, every time
- **Suggested match**: probabilistic or fuzzy match — flagged as `"confidence": "suggested"` and **not accepted** until explicitly persisted to the registry by a human
- **Unresolved entry**: an input value that could not be mapped to a single canonical ID

---

## Input Contract

### CSV input
- Same byte-oriented CSV rules as `rvl`: header required, UTF-8 BOM stripped, delimiter auto-detected (same algorithm)
- `--column` specifies the column containing IDs to resolve
- Column must exist in the input (else REFUSAL `E_COLUMN_NOT_FOUND`)
- All rows are processed; blank records (all fields empty after ASCII-trim) are skipped
- Input values are ASCII-trimmed before lookup. If a value is empty after trim (but the row is not a blank record), it is classified as unresolved with reason `"empty_value"` without performing a registry lookup — an empty string is never a valid identifier. This is distinct from `"no matching rule"` which means a non-empty value had no registry entry.

### JSONL input
- One JSON object per line
- `--column` specifies the field name containing IDs to resolve
- Field must exist in each object (missing field on a line => that line is unresolved with reason `"missing_field"`)
- Input values are string-coerced and ASCII-trimmed before lookup. JSON `null` is treated as a missing value (unresolved with reason `"null_value"`), not coerced to the string `"null"`. Objects and arrays are unresolved with reason `"non_scalar_value"` (IDs are scalars; structured values aren't coercible to a lookup key). Numbers and booleans are coerced to their JSON string representation (e.g., `42` → `"42"`, `true` → `"true"`).

### Parquet and XLSX input
- Read by the shared `cmdrvl-tabular` reader, which renders every cell as text (whole numbers without a decimal point)
- Cells are then handled as CSV fields are: ASCII-trimmed, blank rows skipped, an empty lookup cell unresolved with reason `"empty_value"`. The reader does not distinguish a null from an empty string
- The same table gives the same mapping artifact as CSV
- `--max-bytes` applies to the file's size on disk
- The reader refuses what it cannot render faithfully (for example nested values, formula errors and encrypted workbooks). Those arrive as `E_PARSE`, with the reader's own code in the message

### Identifier encoding
- Input values and canonical IDs in JSON output use the same encoding as `rvl`:
  - `u8:<utf8-string>` if valid UTF-8 with no ASCII control bytes
  - `hex:<lowercase-hex-bytes>` otherwise

---

## Registry Format

A registry is a versioned directory of JSON mapping files.

```
registries/cusip-isin/
+-- registry.json            # Metadata: id, version, description, updated
+-- cusip-to-isin.json       # Mapping file: array of { input, canonical_id, canonical_type, rule_id }
+-- cusip-to-ticker.json     # Mapping file
```

### `registry.json` schema
```json
{
  "id": "cusip-isin",
  "version": "3.2.1",
  "description": "CUSIP to ISIN and ticker mappings",
  "updated": "2026-01-15",
  "entry_count": 48291
}
```

`default_id_scheme` is optional metadata for self-authored registry maintenance. Existing registries without it remain valid. When present, `canon registry next-id` and `canon registry mint` can allocate IDs without a prefix argument, and `canon registry add-entry` validates explicit canonical IDs against the convention.

```json
{
  "default_id_scheme": {
    "prefix": "PPL",
    "zero_pad": 3
  }
}
```

### Mapping file discovery
- All `*.json` files in the registry directory except `registry.json` and `_build.json` are treated as mapping files
- Subdirectories are ignored (flat structure only in v0)
- Non-JSON files (e.g., `.md`, `.txt`) are ignored
- If a discovered `.json` file is not a valid mapping file (wrong schema, malformed JSON) → REFUSAL `E_BAD_REGISTRY`
- Files are evaluated in filename-sorted (lexicographic) order for match precedence

### Mapping file schema (each entry)
```json
{
  "input": "037833100",
  "canonical_id": "AAPL",
  "canonical_type": "ticker",
  "rule_id": "CUSIP_TO_TICKER"
}
```

### Registry types

Registries vary in complexity. `canon` treats all registries uniformly — input values in, canonical IDs out, unresolved entries flagged — but internal structure differs by domain:

| Registry type | Matching | v0? | Example |
|---------------|----------|-----|---------|
| **ID mapping** | Exact lookup (input ID -> canonical ID) | Yes | CUSIP->ISIN, ticker normalization |
| **Alias resolution** | Exact lookup with pre-populated variants | Yes | "Alpha Entity LLC" / "Alpha Entity" -> entity ENT-00012 (each variant is a separate registry entry) |
| **Entity workbench** | Multi-field deterministic evidence outside the lookup path, promoted into flat aliases and sidecars | Yes, via `canon entity` | "Alpha Entity Holdings" / "Alpha Entity" -> entity ENT-00012 |
| **Cross-source linkage** | Two-row-set deterministic matching under an explicit strategy, promoted into flat registry entries | Yes, via `canon entity link` | Reference row `R-223` -> target row `T-771` |
| **Property/address identity** | Address/geospatial/name evidence under a property-specific strategy | Future | Property address variants -> canonical property P-00456 |

ID mapping and alias resolution both use the same v0 lookup mechanism: exact
byte match after ASCII-trim. The difference is how the registry is authored
(one entry per ID vs many entries per entity). `canon entity` cluster and link
modes are not new lookup match modes; they are workbench modes that use
deterministic evidence to manufacture audited registry updates. Property-specific
identity remains future work.

### Registry creation patterns

Registry creation has two supported operational shapes:

- **Provider-fetched:** `canon registry build` consumes a seed corpus and writes a normal registry directory plus `_build.json` provenance. Provider calls happen only during maintenance; normal lookup never calls providers. OpenFIGI-backed builds materialize corpus-scoped CUSIP, ISIN, or SEDOL mappings into ordinary registry files and do not become a provider-backed resolver.
- **Self-authored:** operators create canonical entities by convention using `canon registry default-id-scheme`, `next-id`, `mint`, and `add-entry`. The durable product is still flat mapping entries that exact lookup can resolve.

Self-authored registry maintenance is not a resolution workbench. It does not score candidates, inspect multiple columns, or infer that two observations represent the same entity. It records an operator's accepted alias decision as deterministic registry data.

### Registry governance

- Registry content is separate from the engine. Example, demo, private, or
  commercial registry packages are still ordinary versioned registries that the
  operator references with `--registry <PATH>`.
- Canon core does not contain special built-in resolution for sectors, deals,
  servicers, providers, or ontology terms. Those choices belong in registry
  packages, profiles, provider materializers, or extensions.

### Versioning

- Registries are versioned at the directory level (`registry.json` carries the version)
- Follows semver: any entry addition, modification, or removal bumps the version
- The `registry.json` version is recorded in `canon` output for reproducibility
- Directories are inspectable, diffable, and versionable in git
- `entry_count` in `registry.json` is advisory (for display/logging) — `canon` does not refuse on mismatch with actual entry count, but logs a warning to stderr if they differ

---

## Lookup Behavior

### Resolution order
1. Load registry from `--registry` path
2. Validate registry format (refuse on malformed registry)
3. Parse input file, extract `--column` values
4. For each unique input value (after ASCII-trim and special-case classification):
   - If value is empty string → unresolved with reason `"empty_value"` (no lookup)
   - If value originated from JSONL `null` → unresolved with reason `"null_value"` (no lookup)
   - If value originated from a missing JSONL field → unresolved with reason `"missing_field"` (no lookup)
   - If value originated from a JSONL object or array → unresolved with reason `"non_scalar_value"` (no lookup)
   - Otherwise: look up in registry via exact byte match against `input` fields
   - If match: record mapping (input, canonical_id, canonical_type, rule_id, confidence)
   - If no match: record as unresolved with reason `"no matching rule"`

### Match precedence
- Exact match (byte-for-byte after ASCII-trim) takes priority
- Within a registry, mapping files are evaluated in filename-sorted order
- First match wins (no ambiguity — if two rules could match, the first one by file order + entry order is used)

### Normalization and alias matching (v0)
Alias resolution in v0 is **not fuzzy** — it is exact lookup against pre-normalized registry entries. The registry author is responsible for including all known variants as separate `input` entries:

```json
{"input": "Wells Fargo", "canonical_id": "C-00012", ...}
{"input": "Wells Fargo Bank, N.A.", "canonical_id": "C-00012", ...}
{"input": "WFB", "canonical_id": "C-00012", ...}
```

`canon` does not normalize input values beyond ASCII-trim. No uppercasing, no punctuation stripping, no stemming. This keeps the matching fully deterministic and transparent — the registry is the complete source of truth for what matches.

If a registry needs case-insensitive matching, it must include all case variants as entries (or a future `canon` version may support a per-registry `match_mode` field in `registry.json` — see v1 ideas).

> **Rationale:** Implicit normalization rules are a common source of subtle bugs in entity resolution systems. By keeping v0 matching purely exact (post-ASCII-trim), every resolution is directly traceable to a specific registry entry. The registry is auditable; the matching is trivial.

### Suggestions vs accepted mappings
- Suggestions may be probabilistic (e.g., fuzzy name matching), but **accepted mappings are deterministic, persisted, and versioned**
- v0 only supports deterministic matching (exact lookup + alias resolution)
- Probabilistic suggestions (via `canon suggest` mode) are deferred to v1

### Duplicate input values
- Input values are deduplicated before lookup — each unique value is resolved once
- `mappings[]` and `unresolved[]` contain one entry per **unique input value**, not one per row
- `summary.total` counts unique input values (after ASCII-trim), not row count
- Row count is not tracked in output (the tool maps values, not rows)
- This keeps output size proportional to cardinality, not file length (500 unique CUSIPs = 500 mapping entries, regardless of whether the file has 500 or 500k rows)

### Unresolved entries and hypotheses
- When `canon` cannot resolve an input to a single canonical ID, it emits the entry as `unresolved` with the reason
- Downstream systems (e.g., the data factory's decode policy) may hold unresolved entries as provisional hypotheses rather than treating them as terminal failures

---

## Output (JSON: `--emit json`, default)

Single JSON object on stdout. This is the default output mode and the format used for `--map-out` in CSV mode.

### Schema (`canon.v0`)
```json
{
  "version": "canon.v0",
  "outcome": "PARTIAL",
  "registry": {
    "id": "cusip-isin",
    "version": "3.2.1",
    "source": "registries/cusip-isin/"
  },
  "summary": {
    "total": 4183,
    "resolved": 4150,
    "unresolved": 33
  },
  "redacted": true,
  "mappings": [
    {
      "input": "u8:037833100",
      "canonical_id": "u8:AAPL",
      "canonical_type": "ticker",
      "rule_id": "CUSIP_TO_TICKER",
      "confidence": "deterministic"
    }
  ],
  "unresolved": [
    {
      "input": "u8:UNKNOWN123",
      "reason": "no matching rule"
    }
  ],
  "refusal": null
}
```

### Field definitions

| Field | Type | Description |
|-------|------|-------------|
| `version` | string | Always `"canon.v0"` |
| `outcome` | string | `"RESOLVED"`, `"PARTIAL"`, `"UNRESOLVED"`, or `"REFUSAL"` |
| `registry.id` | string | Registry identifier |
| `registry.version` | string | Registry semver |
| `registry.source` | string | Path to registry directory (as provided via `--registry`; may be relative or absolute — consumers should not assume filesystem semantics) |
| `summary.total` | integer | Count of unique entries processed: unique normal input values (after ASCII-trim, excluding blank records) plus one per distinct special reason that fired (see Dedup rules below) |
| `summary.resolved` | integer | Count of successfully mapped entries |
| `summary.unresolved` | integer | Count of entries that could not be mapped |
| `redacted` | boolean | Present on `RESOLVED`/`PARTIAL`/`UNRESOLVED` outputs. `true` when `input` and `canonical_id` values are masked as `"[REDACTED]"` (the zero-retention default); `false` when `--explicit` reveals them. Absent on `REFUSAL` (no values to mask). A discovery breadcrumb so consumers can detect masking without parsing `--help` |
| `mappings[]` | array | One entry per resolved input |
| `mappings[].input` | string | Original input value. Identifier-encoded by default (`u8:`/`hex:`); plain UTF-8 without `u8:` only when `--explicit --plain-json-values` is used |
| `mappings[].input_encoding` | string | Optional. Present only with `--explicit --plain-json-values`; `"utf8"` for plain text or `"hex"` for `hex:<bytes>` fallback |
| `mappings[].canonical_id` | string | Resolved canonical ID. Identifier-encoded by default (`u8:`/`hex:`); plain UTF-8 without `u8:` only when `--explicit --plain-json-values` is used |
| `mappings[].canonical_id_encoding` | string | Optional. Present only with `--explicit --plain-json-values`; `"utf8"` for plain text or `"hex"` for `hex:<bytes>` fallback |
| `mappings[].canonical_type` | string | Type/namespace of the canonical ID |
| `mappings[].rule_id` | string | Which mapping rule produced this match |
| `mappings[].confidence` | string | `"deterministic"` or `"suggested"` (v0: always deterministic) |
| `unresolved[]` | array | One entry per unresolved input |
| `unresolved[].input` | string\|null | Original input value. Identifier-encoded by default (`u8:`/`hex:`); plain UTF-8 without `u8:` only when `--explicit --plain-json-values` is used. `null` for special reasons (`"empty_value"`, `"null_value"`, `"missing_field"`, `"non_scalar_value"`) |
| `unresolved[].input_encoding` | string | Optional. Present only with `--explicit --plain-json-values` when `input` is not null; `"utf8"` for plain text or `"hex"` for `hex:<bytes>` fallback |
| `unresolved[].reason` | string | Why resolution failed (see reason values below) |
| `refusal` | object/null | Refusal envelope (null unless REFUSAL) |

**Invariant:** `summary.total == summary.resolved + summary.unresolved`. Every unique input value is classified as exactly one of resolved or unresolved — there is no third bucket.

### Confidence values
- `"deterministic"` — exact match in versioned registry, fully reproducible
- `"suggested"` — probabilistic match, **not accepted** until explicitly persisted to registry (v1)

### Unresolved reason values (v0)

| Reason | Trigger |
|--------|---------|
| `"no matching rule"` | Non-empty input value had no exact match in the registry |
| `"empty_value"` | Input value was empty after ASCII-trim (CSV: non-blank row with blank column; JSONL: empty string field) |
| `"missing_field"` | JSONL object did not contain the `--column` field |
| `"null_value"` | JSONL field value was JSON `null` |
| `"non_scalar_value"` | JSONL field value was an object or array (not coercible to a string ID) |

**Dedup rules for special reasons:** `"empty_value"`, `"null_value"`, `"missing_field"`, and `"non_scalar_value"` each produce at most one unresolved entry regardless of how many input rows triggered them (same dedup principle as regular values). For these entries, `unresolved[].input` is `null` (JSON null, not the string `"null"`) since there is no meaningful input value to report. Each distinct reason that fires contributes 1 to `summary.total` and 1 to `summary.unresolved`.

### Note on output size
The `mappings` and `unresolved` arrays contain one entry per **unique** input value (see Duplicate Input Values above). For registries with high cardinality (e.g., 50k unique CUSIPs), the output JSON can still be large. `canon` emits the complete mapping for pack/audit integrity — agents processing the output should use streaming JSON parsers. The `summary` object provides aggregate counts without reading the full arrays.

---

## Output (CSV: `--emit csv`)

When `--emit csv` is specified, stdout is the original CSV with one column appended: the resolved canonical ID.

### Behavior
- Every row from the input CSV is preserved exactly (same delimiter, same quoting, same field values)
- A new column is appended at the end of each row (header + data)
- Header gets the canonical column name (`<COLUMN>__canon` or `--canon-column` value)
- Resolved rows: the raw `canonical_id` value from the registry match — no identifier encoding prefix (i.e., `AAPL`, not `u8:AAPL`). Identifier encoding (`u8:`/`hex:`) is a JSON output concern only. `canonical_type` and `rule_id` are in the JSON mapping artifact only.
- Unresolved rows: empty string in the new column
- Blank records: passed through unchanged (canonical column is empty). Note: blank rows appear in CSV output but are excluded from the JSON mapping artifact's `summary.total`, `mappings[]`, and `unresolved[]` — the CSV preserves row structure while the JSON counts unique processable values.
- Delimiter matches the input file's detected delimiter
- Quoting follows the input file's detected escape mode

### Example
```
$ cat tape.csv
cusip,balance,rate
037833100,1000000,3.5
594918104,500000,4.2
UNKNOWN99,250000,2.8

$ canon tape.csv --registry registries/cusip-isin/ --column cusip --emit csv
cusip,balance,rate,cusip__canon
037833100,1000000,3.5,AAPL
594918104,500000,4.2,MSFT
UNKNOWN99,250000,2.8,

$ echo $?
1  # PARTIAL — one unresolved row
```

### Pipeline: canon -> rvl (the real workflow)
```bash
# Canonicalize, then compare by canonical ID — no manual join
canon nov.csv --registry registries/cusip-isin/ --column cusip --emit csv > nov.canon.csv
canon dec.csv --registry registries/cusip-isin/ --column cusip --emit csv > dec.canon.csv
rvl nov.canon.csv dec.canon.csv --key cusip__canon

# With mapping artifacts for audit
canon nov.csv --registry registries/cusip-isin/ --column cusip \
  --emit csv --map-out evidence/nov.map.json > nov.canon.csv
canon dec.csv --registry registries/cusip-isin/ --column cusip \
  --emit csv --map-out evidence/dec.map.json > dec.canon.csv
rvl nov.canon.csv dec.canon.csv --key cusip__canon --json > evidence/rvl.json
pack seal evidence/ --note "Q4 recon with canonical IDs"
```

### Refusals in CSV mode
- If `canon` refuses (exit 2), no CSV is written to stdout
- The refusal JSON object is written to stderr (same envelope as JSON mode)
- `--map-out` file is not created on refusal

### Constraints
- `--emit csv` requires CSV input (not JSONL) — REFUSAL `E_EMIT_FORMAT` otherwise
- If the canonical column name (whether default `<COLUMN>__canon` or explicit `--canon-column`) already exists in the input header — REFUSAL `E_COLUMN_EXISTS`
- The canonical column is always the last column (no column reordering)

---

## Refusal Codes (v0)

| Code | Trigger | Next step |
|------|---------|-----------|
| `E_IO` | Can't read input or registry | Check paths |
| `E_ENCODING` | Unsupported text encoding | Convert/re-export as UTF-8 |
| `E_CSV_PARSE` | CSV parse failure | Re-export as standard CSV |
| `E_BAD_REGISTRY` | Registry format invalid (missing `registry.json`, malformed entries) | Fix registry |
| `E_SCOPE_REQUIRED` | Scoped registry lookup was attempted without a query scope | Rerun with `--scope <SCOPE>` after selecting the intended registry scope |
| `E_COLUMN_NOT_FOUND` | `--column` doesn't exist in input | Check column name |
| `E_PARSE` | Can't parse JSONL, Parquet or XLSX input, unrecognized/missing file extension, or `--sheet` with input that is not XLSX | Check format; use `.csv`, `.tsv`, `.jsonl`, `.ndjson`, `.parquet`, or `.xlsx` extension |
| `E_EMPTY_INPUT` | Input has no processable data (header only, empty JSONL, or all rows are blank records) | Check input file |
| `E_TOO_LARGE` | Input exceeds `--max-rows` or `--max-bytes` | Increase limits or reduce input |
| `E_EMIT_FORMAT` | `--emit csv` used with input that is not CSV | Use `--emit json` or provide CSV input |
| `E_COLUMN_EXISTS` | `--emit csv` and canonical column name already exists in input header | Choose a different `--canon-column` name |
| `E_GEO_COMMAND_UNAVAILABLE` | Geo primary command is planned but not implemented in this build | Use `canon geo capabilities --emit json` |

### Refusal output contract
Every REFUSAL prints a single JSON object with the shared refusal envelope:
```json
{
  "version": "canon.v0",
  "outcome": "REFUSAL",
  "registry": null,
  "summary": null,
  "mappings": [],
  "unresolved": [],
  "refusal": {
    "code": "E_COLUMN_NOT_FOUND",
    "message": "Column 'cusip' not found in input file",
    "detail": {
      "column": "cusip",
      "available_columns": ["security_id", "isin", "name"]
    },
    "next_command": "canon positions.csv --registry registries/cusip-isin/ --column security_id"
  }
}
```

Refusals are operator handoffs, not dead ends. Every refusal includes either a `next_command` (mechanical recovery) or explicit escalation guidance.

---

## Pipeline Composition

### The core workflow: canonicalize then compare

`--emit csv` is how `canon` plugs into the spine. Canonicalize both sides, then run `rvl` on the canonical files:

```bash
# Monthly loan tape reconciliation with canonical IDs
canon nov.csv --registry registries/cusip-isin/ --column cusip --emit csv > nov.canon.csv
canon dec.csv --registry registries/cusip-isin/ --column cusip --emit csv > dec.canon.csv
rvl nov.canon.csv dec.canon.csv --key cusip__canon
```

Three commands. No VLOOKUP. No manual join. The canonical column is right there in the file.

### Audit-grade pipeline (with evidence)

```bash
# Canonicalize with mapping artifacts preserved
canon nov.csv --registry registries/cusip-isin/ --column cusip \
  --emit csv --map-out evidence/nov.map.json > nov.canon.csv
canon dec.csv --registry registries/cusip-isin/ --column cusip \
  --emit csv --map-out evidence/dec.map.json > dec.canon.csv

# Compare on canonical IDs
rvl nov.canon.csv dec.canon.csv --key cusip__canon --json > evidence/rvl.json

# Seal everything as evidence
pack seal evidence/ --note "Nov->Dec recon with canonical CUSIPs"
```

### Inspection and debugging (JSON mode)

```bash
# What resolved and what didn't?
canon tape.csv --registry registries/cusip-isin/ --column security_id \
  | jq '.unresolved[]'

# Resolve reviewed entity aliases (inspect the mapping)
canon aliases.csv --registry registries/entities/ --column entity_label \
  | jq '.summary'

# Canonicalize a JSONL file (stdin via -)
cat events.jsonl | canon - --registry registries/entity/ --column entity_id
```

### Registry maintenance reporting

```bash
# Materialize a registry from a provider-backed seed corpus; this is a live provider example, not an offline fixture
OPENFIGI_API_KEY=xxx canon registry build --source openfigi --seed seeds.csv --seed-column cusip --provider-config exchCode=US --output registries/openfigi-cusip/ --version 2026.03.13

# Prove the OpenFIGI provider path locally without contacting api.openfigi.com
twinning rest --spec ../twinning/tests/fixtures/rest/openfigi_v2_v3/response-stub-schema.yaml --server-variable basePath=v3 --auth-mode shape --run 'canon registry build --source openfigi --seed seeds.csv --seed-column cusip --provider-config id_type=ID_CUSIP --provider-config exchCode=US --provider-config api_key=stub-key --provider-config base_url="$TWIN_BASE_URL/v3/mapping" --output registries/openfigi-cusip/ --version 2026.06.09'

# What changed between two registry versions?
canon registry diff --old registries/openfigi-cusip-v2026.02/ --new registries/openfigi-cusip-v2026.03/

# How well does the current registry cover a seed corpus?
canon registry audit seeds.csv --registry registries/cusip-isin/ --column cusip
canon registry audit seeds.csv --registry registries/cusip-isin/ --column cusip --emit summary

# Establish a self-authored ID convention
canon registry default-id-scheme --registry registries/people/ --prefix PPL --zero-pad 3

# Preview the next local ID without writing
canon registry next-id --registry registries/people/

# Mint one canonical ID with an initial exact alias
canon registry mint --registry registries/people/ --canonical-type person --with-alias 'aliases.json=Jane Doe:MANUAL'
canon registry mint --registry registries/properties/ --canonical-type cmbs_property --prefix PROP --scope deal=CIK1690255 --with-alias 'properties.json=41-001:absee_property_alias'

# Add another exact alias to an existing canonical ID
canon registry add-entry --registry registries/people/ --alias-file aliases.json --canonical-id PPL-001 --input 'J. Doe' --rule-id MANUAL
```

---

## Rust Implementation Sketch

### Core crates
- `clap` for CLI (derive)
- `csv` for CSV parsing (streaming, same engine as `rvl`)
- `serde` + `serde_json` for JSON I/O
- `rusqlite` (bundled) for derived registry index
- `blake3` for hashing (witness protocol)

### Registry loading
- Source of truth: directory of JSON mapping files (git-friendly, inspectable, diffable)
- Derived index: SQLite database built automatically on first use, stored inside the registry directory as `_index.sqlite` (`.gitignore`d, rebuilt when stale). Requires write permission to the registry directory on first use or when stale.
- Staleness check: compare `registry.json` version + file modification times against SQLite metadata
- Rebuild is automatic and logged to stderr (no separate subcommand needed for v0)
- This gives git-friendly source files AND sub-millisecond queries against 389K+ entries

### Lookup implementation
- v0: exact-match query (ASCII-trimmed input against registry `input` field) via SQLite
- Alias resolution uses the same exact-match path — the registry author pre-populates all known variants as separate entries
- Multi-column entity resolution does not run inside this lookup path. Domain
  workbenches such as `canon entity` run before lookup promotion, then write flat
  registry entries and sidecars that this lookup path can consume exactly.

### Core data types
```
Mapping { input, canonical_id, canonical_type, rule_id, confidence }
Unresolved { input, reason }
Registry { id, version, source, entries }
```

### Processing

**JSON mode (`--emit json`, default):**
- Parse input CSV/JSONL in streaming fashion, collecting unique input values into a `HashSet`
- Resolve each unique value once against the SQLite index
- Build `mappings` and `unresolved` lists in memory (bounded by unique value count, not row count)
- Emit single JSON object at end

**CSV mode (`--emit csv`):**
- Pass 1: stream input, collect unique column values into a `HashMap<input_value, canonical_id|None>`
- Resolve all unique values against the SQLite index (single batch query)
- Pass 2: stream input again, appending the canonical column to each row using the lookup map
- Memory: bounded by unique value count (the lookup map), not row count
- The CSV writer preserves the input's delimiter and quoting
- If `--map-out` is specified, the JSON mapping artifact is written after pass 2 completes

### Witness protocol
- Same pattern as `rvl`: hash inputs, hash output, append witness record
- `output_hash`: in JSON mode, hash the JSON mapping blob. In CSV mode, hash the CSV bytes as they stream through stdout (incremental BLAKE3 — the hasher sees the same bytes the pipe does).
- ~100-150 LOC in a `witness` module
- Never block on witness failure

---

## Testing Philosophy

Must-pass (v0)
- exact match resolves correctly with registry version recorded
- missing column in input => REFUSAL (`E_COLUMN_NOT_FOUND`)
- malformed registry => REFUSAL (`E_BAD_REGISTRY`)
- empty registry (valid format, zero entries) => all inputs unresolved, outcome UNRESOLVED, exit 1
- all inputs resolve => outcome RESOLVED, exit 0
- some inputs unresolved => outcome PARTIAL, exit 1
- zero inputs unresolved, all resolved => outcome RESOLVED, exit 0
- zero inputs resolved, all unresolved => outcome UNRESOLVED (not PARTIAL), exit 1
- input with blank records => blanks skipped, counts correct
- JSONL input with missing field => unresolved with `"missing_field"` reason
- JSONL input with `null` field value => unresolved with `"null_value"` reason (not string-coerced)
- CSV input with empty column value (non-blank row) => unresolved with `"empty_value"` reason
- JSONL input with object/array field value => unresolved with `"non_scalar_value"` reason
- file with no extension or unrecognized extension => REFUSAL (`E_PARSE`)
- registry version is recorded in output (reproducibility)
- same input + same registry version + same `--registry` path = byte-identical output (determinism). Note: `registry.source` in JSON output reflects the CLI argument verbatim, so different paths to the same registry produce different `registry.source` values — all other fields are path-independent.
- large input (100k+ rows) completes without OOM
- `--max-rows` / `--max-bytes` enforcement => REFUSAL (`E_TOO_LARGE`)
- identifier encoding: non-UTF-8 bytes in input values => `hex:` rendering
- alias resolution: variant names resolve to same canonical ID
- Unicode edge cases in input values handled without panic
- `--emit csv`: output has original columns + canonical column appended
- `--emit csv`: resolved rows have canonical ID, unresolved rows have empty canonical column
- `--emit csv`: delimiter and quoting match input file
- `--emit csv`: default canonical column name is `<column>__canon`
- `--emit csv`: `--canon-column` overrides the name
- `--emit csv` + JSONL input => REFUSAL (`E_EMIT_FORMAT`)
- `--emit csv` + canonical column name already in header => REFUSAL (`E_COLUMN_EXISTS`)
- `--emit csv` + `--map-out`: JSON mapping artifact matches what `--emit json` would produce
- `--emit csv`: PARTIAL exit code 1 but CSV is still fully written (unresolved rows are visible, not dropped)
- `--emit csv` + `--emit json` consistency: for the same input + registry, the CSV canonical column values correspond to the `mappings[].canonical_id` values in JSON output after stripping the identifier encoding prefix (CSV has `AAPL`, JSON has `u8:AAPL` — same value, different representation)
- `registry diff`: deterministic added/removed/changed/unchanged counts and detail for known registry fixtures
- `registry audit`: exit 0 even when unresolved seeds exist, with stable `resolved`, `unresolved`, `canonical_targets`, and `rule_hits` sections
- `entity review export`: same result artifact bytes produce byte-identical review artifacts with stable review IDs
- `entity review import`: clean reviewed decisions write alias, trusted-anchor, pending-escrow, and cannot-link patches with proof hashes
- `entity review import`: refuses duplicate review IDs, malformed decisions, stale registry snapshots, trusted-anchor conflicts, and unaudited alias/anchor promotions
- `entity review` CSV export/import round-trips decisions and registry snapshot metadata

Never allow
- silent resolution failures (every unresolved entry must be reported)
- auto-accepting probabilistic matches as deterministic
- resolving against an unversioned registry
- different output for the same input + registry version

---

## Success Criteria (Real World)
- `canon --emit csv | rvl` replaces a VLOOKUP-then-eyeball workflow in under 60 seconds
- an analyst opens the `.canon.csv` in Excel and sees the canonical column right there — no join required
- registry diffs show exactly what changed between versions
- registry audits show which seed values resolved, which stayed unresolved, and which canonical targets and rule IDs were exercised
- the mapping output is inspectable: every resolution traceable to a registry entry + rule ID
- "who is Wells Fargo in this dataset?" has one answer, with a rule ID
- someone deletes a VLOOKUP spreadsheet because `canon --emit csv` made it unnecessary

If any feature makes the mapping less inspectable or the pipeline less composable, cut it.

---

## v1 Ideas (Only If v0 Is Loved)

### `canon suggest` — probabilistic matching
- LLM-assisted or fuzzy-matching mode for unresolved entries
- Emits suggestions with `"confidence": "suggested"` — never auto-accepted
- Human reviews suggestions, accepts into registry, re-runs for deterministic resolution
- This is the onramp for new registries: run `canon suggest`, curate results, freeze into a registry

### Registry `match_mode` (normalized matching)
- Per-registry `match_mode` field in `registry.json` (e.g., `"exact"`, `"case_insensitive"`, `"normalized"`)
- Eliminates the need for registries to enumerate all case variants
- Normalization rules defined per mode, documented and deterministic
- `strsim` crate (Jaro-Winkler, Sorensen-Dice) for fuzzy candidate scoring in suggest mode

### Future workbench directions
- Cross-source structural linkage lives under `canon entity link`; future work should extend that workbench namespace rather than reintroduce a sibling public command
- Property/location identity lives in the bounded `canon geo` workbench described by `PLAN_CANON_GEO.md`; it compiles typed evidence into local constraint components and exact residuals rather than adding heuristics to runtime lookup
- Geo source instances and vendor semantics belong in versioned adapters, regional inventories, and resolution profiles; core dispatches evidence classes/entity levels and does not require a named parcel source
- Phonetic blocking via `rphonetic` (Metaphone, Soundex) may be useful for candidate generation, not auto-accepted lookup
- H3 blocking via `h3o` is implemented for Geo ownership/work units; it is an index only, never geometric truth, and exact solving remains tile + controlled halo -> incidence components -> small residuals
- Address normalization (US abbreviations: ST->STREET, AVE->AVENUE, etc.) belongs in the workbench strategy, not the core lookup kernel

### ID validation
- CUSIP format validation + check digit computation via `cusip` crate
- ISIN format validation via `isin` crate
- Validate input IDs before lookup (refuse malformed IDs with a new `E_INVALID_ID` code)

### Fellegi-Sunter probabilistic matching (v1+)
- Comparison vectors -> log-likelihood ratios -> threshold
- Weights trained offline, applied deterministically at runtime
- ~500 LOC of Rust

### `libpostal` integration (v1+)
- Statistical address parser for complex address variants
- FFI binding (~2 GB data files)
- Only for entity resolution registries with address matching

### Registry push/pull
- `canon push` / `canon pull` for data-fabric integration
- Share registries across teams with version tracking

### Decision notes
**Entity registry format:** The v0 registry format (flat JSON mapping files)
handles ID mapping and alias resolution cleanly. Richer identity domains may
need sidecars for anchors, escrow, review, and proof metadata. The durable
lookup asset is still flat registry entries plus derived indexes; multi-column
matching logic belongs in workbench execution, not in the core lookup
implementation.

---

Final rule: If you can't explain the mapping to someone staring at a spreadsheet, it doesn't ship.
