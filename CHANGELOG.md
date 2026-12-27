# Changelog

## 0.29.2 — 2026-12-27

### Fixed

- Session commit keeps conflicts between spellings of one incumbent in the
  solve for review. It checks proposed cannot-links against the final alias
  mapping before writing either. Both registry lint profiles flag existing
  exclusions that resolve to a single ID.
- Registry anchors with no observations no longer produce session aliases.
  A reviewed detach can leave a canonical ID in memory without causing a
  later commit to write that ID as its own spelling.

For a registry already carrying an invalid exclusion, inspect `registry lint`
and review the affected pair with `registry correct`. Upgrading preserves the
stored evidence.

## 0.29.1 — 2026-12-26

### Fixed

- Scoped numeric and categorical conflicts now reach the session evidence
  stream as authoritative distinct assertions. In 0.29.0 the generated
  assertions used a reserved field and were rejected.
- `session derive` refuses a batch containing invalid generated assertions
  before publishing evidence. The refusal identifies the first rejected line.
- Solve suppresses name-structure relations between aliases of one incumbent
  in the same registry and grain. A fully resolved session can commit without
  creating an edge or bumping the version. Explicit and stored loops still fail.

For affected sessions, rerun derive with the original profile and inputs,
then solve again before commit. Confirm that `rejected_assertions` is zero.

## 0.29.0 — 2026-12-26

### Added

- `registry correct` can activate or retire a reviewed identity policy, split
  an ID into mutually excluded partitions, move selected relation endpoints
  and repair selected collapsed edges. These operations require a base hash.
- `registry export --format relations-seed` exports directed facts with raw
  and resolved endpoints, provenance and a pinned snapshot in CSV or Parquet.
  Use `--schema-out` for dbt column definitions.
- Session profiles can declare scoped attribute conflicts with exact filters,
  dated windows, categorical exclusions and inclusive fixed-point thresholds.
- Relationship discovery can follow one declared directed edge from a grounded
  neighbor. Supply the exported closure directory. The extra hop uses the
  comparison budget and supplies review candidates only.

### Fixed

- Registry writes check declared constraints and active exclusions against the
  proposed mapping. Solve checks the whole component against incumbent values.
- Session publication checks directed endpoints before writing aliases. Local
  identity redirects resolve within their registry and grain. A collapsed
  relation requires a reviewed correction.

### Evaluation

The four-shape CLI replay covers synthetic facilities, securities, share
classes and legal organizations. The bridge test checks a candidate with the
edge present, with its closure unavailable and with the edge removed.
Held-out discovery gains remain unmeasured.

## 0.28.0 — 2026-12-26

### Added

- `session frontier`, `next`, `explain` and claims now use the evidence
  requirements recorded by the solver. Each review lists its eligible kinds,
  credited origins and remaining requirements for each policy alternative.
- `session frontier --guidance guide.json` compares proposed answers in
  memory and plans requests against caller-supplied capabilities and costs.
  `session frontier record` stores acquisition attempts under a worker claim.
  The agent obtains evidence externally and returns it through ordinary intake.
- Relationship profiles can opt into `discovery.expand_accepted_neighbors`
  for dated paths to observed neighbors with supporting identity evidence.
  A new solve checks the paths against the current decisions and vetoes.
  Discovery candidates require separate proof before acceptance.

### Evaluation

The new replay tools compare name candidates and investigation strategies
under fixed review limits. The available borrower adjudications and synthetic
replays cover regression behavior. Held-out cross-domain gains remain unmeasured.

## 0.27.2 — 2026-12-22

### Fixed

- A shared trade name needs corroboration to join entities during session solve.
  This also applies to earlier sessions that stored derived DBA matches as
  asserted aliases. Matches to the primary legal name and explicit renames
  retain their existing evidence strength.
- A reviewed `distinct` adjudication can veto derived trade-name support for
  its pair. Canon retains the original evidence and applies its existing
  conflict and review rules to other evidence.

## 0.27.1 — 2026-12-20

### Fixed

- OpenFIGI issuer matching folds straight and curly intra-word apostrophes
  while preserving protected tier boundaries.
- Profiles can set `word_boundary_truncation_limit: 20` to recover legacy
  issuer names cut at a whole word. The next word must exceed the configured
  width, and the cut must preserve every protected issuer tier.

## 0.27.0 — 2026-12-19

### Added

- OpenFIGI match profiles can declare distinct subtypes, prefer a proven
  match over an incomplete record, corroborate an unnamed issuer from a
  sibling ticker, and allow narrowly defined issuer truncation or month-end
  maturity rounding. Competing proven tranches stay in review.

### Changed

- OpenFIGI subtype spellings are now profile data. Profiles that relied on
  the built-in TERM, REV or DDTL spellings should declare them under
  `subtype_aliases`. See the [migration example](docs/PLAN_CANON.md#openfigi-search-evidence).
- `registry search-evidence` can match an issuer with one omitted legal
  suffix and rejects explicitly perpetual records against dated filings.

## 0.26.1 — 2026-12-19

### Changed

- Reuse a line buffer when reading pending reviews and cannot-links from
  registry JSONL sidecars. Record order and line-based diagnostics are preserved.

## 0.26.0 — 2026-12-19

### Added

- Session rules can use `unless_shared_key` on a single-valued key. Every
  observation carrying a conflicting value must supply the same authoritative
  key. Commit retains the pairing for later sessions. Explicit vetoes, other
  key conflicts and distinct registry IDs still block a merge.
- OpenFIGI match profiles can declare `seniority_tokens` to distinguish
  candidates by `attrs.seniority`. A `currency_by_security_type` suggestion
  can produce an unkeyed review candidate when currency evidence is missing.

### Changed

- `registry search-evidence` recognizes equivalent legal suffixes, dotted
  initials and normalized 22–26 character issuer prefixes. Clipped issuer
  tiers stay in review. The default policy excludes untyped deal headers
  even when they are the only result.

## 0.25.0 — 2026-12-19

### Added

- `canon registry search-evidence` matches verified OpenFIGI search captures
  offline against filing observations. It emits separate provider observations
  and session assertions with response provenance. Ambiguous and incomplete
  results stay in review, and only unambiguous exact matches receive FIGI keys.

### Changed

- Session solve reads component edges from sorted ranges and indexes persisted
  cannot-links and pending reviews. Evidence loading reuses serialization
  storage. The retained review-heavy replay produces byte-identical output.

## 0.24.0 — 2026-12-18

- Sessions can import reviewed YAML decisions with `session assert --adjudications`.
  The resulting aliases, vetoes and typed relations carry the source document
  digest and follow the existing solve and commit rules.
- Derive profiles can require all declared corroborating attributes on the
  cited observations, with optional disjoint source origins. Named regex
  replacements and repeatable footnote removal extend normalization pipelines.
- Explicit standalone rules can mint with uncontested multi-valued authoritative
  keys or a minimum independent-lineage policy. The lineage policy records its
  own authority in the solve and closure.
- Commit indexes observation, escrow and registry alias lookups. Evidence
  export reads exact closure bytes from the durable commit receipt.

## 0.23.0 — 2026-12-16

### Added

- `canon session solve --relationship-profile` finds review candidates through
  shared, dated relationships to scoped registry identities. Profiles bound
  posting size, comparison work, and review slots. The frontier shows the
  candidate and its witness IDs, and `session explain --relationship-profile`
  reads the original source paths and registry bindings.
- `canon session derive --builtin-profile organization-name-review` adds
  opt-in name comparisons for organizations, including dotted or spaced
  initials. Declared context profiles can also retrieve candidates that fill
  the same scoped role or share composite attributes.
- `canon session frontier --include-candidates` and frontier claims can
  surface those review candidates. They still require independent
  corroboration before acceptance.

### Fixed

- Tier B counts source origins from eligible support only. Multiple
  comparisons over one string contribute no additional origins.
- A recorded relationship or cannot-link prevents a false merge through
  intermediate aliases. A review-only edge to an incumbent can no longer
  inherit acceptance from another edge. Class and series markers survive
  legal-name normalization.

## 0.22.0 — 2026-12-14

Changed:

- A reviewed `distinct` now splits a contradiction cluster in an evidence
  session when reviewed decisions place every member, whether the two sides
  share an authoritative key or were joined by other positive evidence. A value
  the two sides share is reported in `ambiguous_keys`, and commit writes no
  alias for it. A split the registry already answers with one ID stays a
  contradiction, with the reason named.

Fixed:

- `strip_footnote_marks` removes terminal footnote markers written in
  superscript parentheses, such as `Acme Inc⁽⁷⁾`.
- `legal_basename` strips a stacked "Company" before "Inc" or "LLC" as it does
  "Co", so "Acme Co, Inc." and "Acme Company, Inc." share a basename. "Company"
  is still kept before other forms, such as "ULC".

## 0.20.0 — 2026-11-30

Fixed:

- Recommitting unchanged observations no longer duplicates relation facts that
  an earlier release wrote. A session now treats a relation as already in the
  registry when a session wrote the same subject, relation name, object, valid
  time and evidence record ids, whatever vocabulary, package digest, locator or
  closure that fact carries. New evidence records for a relation still add a
  fact. Facts already duplicated in a registry are left as they are, and
  `relation_id` is computed as before.

Changed:

- Evidence sessions use less memory and time on large sessions. On a synthetic
  session of 150,883 observations, 300,000 evidence records and 50 ingest
  shards, peak memory fell from 3,493 MB to under 1,850 MB, and the 50th ingest
  from 2.5 s to 0.6 s. `solve.json` is unchanged on the fixed test input.
- Opening a session stream reads each earlier generation's manifest and only the
  head's files. As a result, damage to a file that a later generation replaced
  or dropped is no longer reported when the head is opened. Every file the head
  uses is still read and verified.

## 0.19.0 — 2026-11-29

Added:

- Session rules can declare roles: `roles: {servicer: servicer_of}`. An
  observation with that `context.role` yields the relation to its deal or loan,
  as the four built-in roles do. This restores, by declaration, the
  `servicer_of` relation that 0.17.0 removed from the engine. Facts are written
  under the vocabulary `canon.entity.session.declared_roles`; a `servicer_of`
  fact written by 0.16.0 is kept as it is and read as a role relation when the
  rules declare it.
- Party grains in sessions. `person`, `org`, `trust`, `fund` and `spe` never
  share a cluster or an id. `related` evidence with `trust_of`, `sponsors`,
  `guarantees`, `manages`, `controls` or `subsidiary_of` may cross two of them,
  in the listed direction only. Any other evidence between two party grains is
  a `grain_mismatch` contradiction. Before this, evidence between a person and
  a trust refused the whole solve as `cross_entity_type_evidence`.
- `session derive` writes a `trust_of` relation between a trust and the person
  it names, when they are declared `trust` and `person` or share one type. It
  was reported only.
- `fund_series` view operator, on in the default derive profile. Two names of
  one type that differ only in a trailing series number ("Fund II", "Fund III")
  get a `distinct` record with `basis.rule: distinct_fund_series` and never
  merge.
- `canon::portable`, an in-memory library API with JSON text in and out and no
  file, database, network or clock: `normalize_identifiers`,
  `lookup_snapshot_json` and `emit_observation_sidecar`. `crates/canon-core`
  builds the same source files for `wasm32-unknown-unknown`. Lookup under a
  scope, JavaScript bindings and sidecar ingestion are not included.
- `canon registry export --format lookup-snapshot` writes the lookup index as
  one JSON document for `lookup_snapshot_json`.
- CI runs the 500k and 50k tests in their own job; `cargo test --features
  integration` no longer runs them (`--features integration,scale` does).

Changed:

- The default derive profile has a new view, so its profile hash changes.
  Derived records carry that hash in `asserted_by`.

Known issue:

- Committing unchanged observations again under a newer canon can write a
  relation fact a second time, because the fact's id includes a digest of the
  relation vocabulary. A registry written by 0.16.0 is affected: its
  `sponsor_of` facts, and `servicer_of` facts once the role is declared in rules.

## 0.18.0 — 2026-11-28

`canon --help` and `canon --describe` now show what canon is for: lookup,
registries and evidence sessions. Nothing was removed from the binary.

Changed:

- Evidence sessions are `canon session ...`. `canon entity session ...` still
  parses and takes the same arguments. Messages, refusals and `next_command`
  values now print the `canon session` spelling; a script that matches those
  strings needs updating.
- `canon --help` lists `doctor`, `capabilities`, `robot-docs`, `registry` and
  `session`. `geo`, `entity`, `strategy`, `inbox`, `package`, `project` and
  `temporal` are hidden: they run when called and `canon <group> --help` works.
- `canon --describe`, `canon capabilities --json` and `operator.json` list 42
  commands instead of 118. `canon capabilities --json --all` prints the contract
  with the hidden groups' rows. A client that read geo or entity rows from
  `--describe` must add `--all`. In the repository, `operator.all.json` is the
  hand-maintained file and `operator.json` is generated from it.
- `canon session derive <SESSION>` runs without `--profile` and `--strategy`. It
  then uses a built-in name comparison (case, punctuation, legal form,
  person-name order, stated alternates) and writes the two files it used to
  `<SESSION>/derive-defaults/`. Passing both flags behaves as before.

Fixed:

- A pair with a `distinct` veto was reported twice by `session solve` and
  `session frontier`: once as vetoed and once as a review pair open to
  corroboration. It is now listed once, as needing a human. The `review` count
  from `solve` is lower by the number of such pairs.
- A `distinct` assertion with no `basis.authority` named the missing field as
  `authority`. The refusal now says `basis.authority` and gives the two accepted
  values (`reviewed`, `authoritative_incompatibility`). The code is still
  `missing_field:authority`.

## 0.17.0 — 2026-11-28

canon is now presented as three things: exact lookup, versioned registries and
evidence sessions. The released binary still contains every command group.

Breaking:

- `canon entity alias-withholding` and `canon entity generalization` are
  removed, with their `canon.evaluation.*` contracts and the
  `canon.evaluation.corpus.v1` schema file. There is no replacement command.
  `canon entity candidate-recall`, `calibrate sweep` and `calibrate em` stay.
- The session engine no longer knows the CMBS relation `servicer_of`, which
  shipped in 0.16.0. Role vocabulary is to come from a profile or session rules.
- `operator.json` and `canon --describe` are now the `operator.v1` document
  (`version` became `tool_version`, `subcommands` became `commands`), and
  `canon doctor --json` emits `cmdrvl.doctor.v1`. The old per-tool doctor schema
  ids are retired.
- For source builds only: a plain `cargo build` is the core. `canon geo` needs
  the `geo` feature, and `canon entity link` with its `src/resolve/` engine needs
  the `workbench` feature. `geo` turns `workbench` on. Released binaries are
  built with `--all-features` and keep both. A build without `workbench` does not
  list `entity link`, and refuses (`E_ENTITY_ARTIFACT_CONTRACT`) to export a
  review from a link artifact or to promote a result that is bound to one.

Evidence sessions:

- Several workers can share one session. `entity session frontier --shard
  <INDEX/TOTAL>` splits the open work, `frontier claim --worker <ID> --limit <N>
  --ttl-secs <S>` leases a batch to one worker and `frontier release` returns
  it. A lease survives a re-solve.
- `ingest` and `assert` run by concurrent processes retry on a stale head, up to
  a bound, instead of failing or losing rows.
- Places resolve through the same loop as names. Grains (site, parcel, building,
  unit, address) are registry kinds. New evidence types: `same_parcel_id`,
  `same_apn`, `address_canonical_match`, `point_in_parcel`, `footprint_overlap`,
  `deed_chain_link`, `assessor_corroboration`, and the vetoes
  `conflicting_authoritative_apn`, `disjoint_parcels` and `grain_mismatch`.
- `ingest` and `assert` read `.parquet` files.
- `session derive` emits `same_slot` evidence from slot fields a profile
  declares.
- A rules file may add `strip_legal_suffix` to
  `incumbent_attach.name_equivalent_steps`, so a later spelling that differs from
  a committed alias only by legal form attaches when that is unambiguous.
- Person names drop trailing credentials ("Dr. Jane Doe, MD"), and `derive`
  compares new spellings of a person with committed ones.
- A relation keeps its identity when the session is solved again.

Lookup and registries:

- Lookup reads `.parquet` and `.xlsx` input through the shared `cmdrvl-tabular`
  reader, with `--sheet <name|index>` for workbooks. `--emit csv` still needs CSV
  input. Other commands read the same formats as before.
- `--json` is shorthand for `--emit json` on lookup and on every registry
  command.
- `registry export --format dbt-seed` and `key-crosswalk` take `--parquet`. The
  search index lists each authoritative session key under its own namespace, and
  entity cards and the search index show cross-grain relations.
- `canon q.csv --registry registry --column name` works: an option value that
  happens to name a subcommand is read as a value.
- `registry mint-batch --prefix` no longer refuses a prefix that differs from
  the registry default. Lint's `scope_collision` checks scoped entries only.
- New discovery commands: `canon doctor triage`, `canon capabilities --json` and
  `canon robot-docs guide`.

Speed:

- The registry SQLite index is built in one transaction.
- Publishing session and entity artifacts forces data to disk far less often:
  once per new object file, and once for the object directory before the commit
  marker, instead of about seven times per object. On macOS this made
  `entity session commit` about three times faster at a few hundred objects.
- The block stage no longer scans every surface per bucket when a profile has no
  active `anchor_conflict` rule.

Documentation and development:

- The README is rewritten around lookup, registries and evidence sessions. The
  full command list moved to `docs/CLI_REFERENCE.md`, and the longer sections to
  `docs/LOOKUP_AND_REGISTRIES.md`, `docs/SCRIPTING_EXAMPLES.md`,
  `docs/ENTITY_PIPELINE.md` and `docs/GEO.md`.
- Plain `cargo test` runs unit tests and doctests only. Tests under `tests/`
  need the `integration` feature.
- The Geo executor version hashed into a Geo plan is now the fixed string
  `0.16.0` instead of the crate version, so a release no longer invalidates
  retained Geo replays.

## 0.16.0 — 2026-11-19

- Entity evidence sessions (`canon entity session ...`): `init`, `ingest`, `assert`,
  `solve`, `commit`, `status`, `explain`, `frontier`, `next`, `export`, `derive`, and
  `sample`, with typed relations, verified evidence artifacts and receipts, per-kind
  session registries (`--registries`), and a commit receipt that hands off the base,
  new and changed files, closures, and export command. A commit with nothing to write
  reports `nothing_to_commit`.
- Registry maintenance: `registry correct` (merge, detach, split, remove_cannot_link,
  and supersede, which records succession rather than sameness), `registry identity`,
  `registry check-id` (`E_BAD_ID`), `--expect-base` pinning, `registry scope-policy`
  with a role scope dimension and scope-collision lint, key aliases in their own
  files with a `key-crosswalk` export, `link-evidence` export, and bounded
  `entity-card` export.
- `standalone.split_shared_names` mints one entity per key for a shared name.
- Person and trust names (Last, First; suffixes; initials), dba/fka alternates and
  member lists, legal-form equivalence, and table-driven security-tail normalization.
  Attribute agreement (`numeric_within_tolerance`, `date_exact`, `categorical_match`)
  now counts as positive evidence.
- Retained Geo replay goldens refreshed for the new crate version
  (`GEO_EXECUTOR_VERSION` is hashed into the plan; see bd-8czc).

- Strategies can opt into `solve: {hard_cannot_link: split_direct}`. Support edges
  between directly hard-cannot-linked surfaces are cut and components recomputed,
  so numbered siblings ("Sub III" / "Sub IV") become separate entities instead of
  one `contradiction`; spelling variants stay merged and a transitive conflict
  still reports as a contradiction. Default behavior is unchanged.
- Strategies can opt into `solve: {standalone_surfaces: include}`: surfaces with no
  support edge become one-surface `escrow` components (reason
  `standalone_surface_no_support`) instead of being absent from the solve. They
  are never auto-promotable.
- New `canon registry mint-batch --from FILE.jsonl`: mint N canonical IDs, each with
  exact starting aliases, in one atomic registry version (one version bump, one
  lint pass; any refusal leaves the registry unchanged).
- The dev profile no longer uses incremental compilation (`.cargo/config.toml`), so
  `target/` stays near 5.5 GB instead of growing ~5 GB per rebuild.

## 0.15.0 — 2026-11-02

- `entity run` now executes `protected_token_conflict`. It was accepted by profile
  validation but never evaluated, so numbered siblings ("Sub III", "Sub IV",
  "Fund II") could share a component. Digit-bearing and series-Roman tokens
  (i–xxxix, two letters or longer) are protected by default; `protect` and
  `protected_tokens` params adjust that. A pair is cut only when its protected
  sets differ and the names share an unprotected token, so "Acme Coffee" vs
  "Acme Coffee Shop" is unaffected. A component containing such a cut is state
  `contradiction`. Profiles that declare the operator (including the shipped
  `cmbs_tenant_label`) may now produce hard cannot-link evidence they did not before.
- `entity run --emit summary` warns on stderr about profile operators that are
  declared but not executed by `run` (for example the shipped `regab_firm_identity`
  guards). JSON mode stays silent. Profile refusals now list the supported
  operators per lane. The operator catalog and an agent how-to are in
  `docs/ENTITY_WORKBENCH_AGENT_GUIDE.md`.
- `entity review export` on a `canon_entity_run.v1` artifact now returns the run's
  items (it returned an empty queue), read from the solve the run hash-binds; the
  queue stays bound to the run. A mismatched solve is refused.
- `entity review export` of a solve no longer emits each escrow component twice
  with the same `review_id`; `review import` refused those queues. An export with
  zero items for a source that counts review groups is refused. The
  `--artifact native-review` refusal for v1 run/solve artifacts names the
  working command.
- `registry mint`, `add-entry`, and `default-id-scheme` now set `updated` to the
  mutation date, as `registry build` does. Refusals leave `registry.json` untouched.

## 0.14.0 — 2026-09-28

- Cluster strategies can declare audit-gated policy acceptance for new identities.
  Qualification requires connected policy-supported evidence, preserves hard
  cannot-links and human overrides, records decision authority, and refuses run
  ceiling overruns. Human review remains the default.
- Policy audits execute the declared strategy against pinned inputs and complete
  identity labels, measuring pair and component precision. Promotion verifies
  the audit, strategy, manifest, and decision ledger before writing exact aliases.
- Attribute-conflict comparators support declared unit ambiguity, unknown zero
  rates, and sentinel dates. Ambiguous comparisons remain visible as soft
  negative evidence; they never create identity support. Genuine mismatches
  remain hard conflicts.
- The instrument profile excludes CUSIP `999999999` and opts into these comparator
  rules. Its content hash changes; downstream profile pins must be refreshed.

## 0.13.0 — 2026-09-28

- Entity profiles can declare exact-view, anchor, composite-key, n-gram, rare-token,
  and supplied alias-pair retrieval. Similarity operators can partition before
  selection and n-grams can use an explicit document-frequency limit. Strategies
  can override declared top-k limits; diagnostics retain the effective configuration.
- Retrieval keys produce candidates for evidence evaluation. They do not establish
  equality. `exact_identity` explicitly preserves the legacy equality-bucket contract.
- Built-in field mappings, canonical views, normalization, and blocking are data.
  Engine behavior no longer selects normalization or core views by profile name.
  Existing custom native profiles that relied on a built-in name for their prepare
  mapping must declare that mapping; `entity profile init` emits complete examples.
- Candidate generation stops at the first actual budget crossing and reports the
  operator and lower-bound counts. `entity run` writes an advisory sampled preflight
  unless the strategy sets `block.preflight: false`.
- N-gram retrieval reuses dense score storage and materializes only selected
  candidates, preserving saturated-score and tie ordering. `canon_entity_topk.v1`
  retains exact drop counts; its `dropped` list is empty rather than unbounded.
- Solver constraint evaluation groups edges once by component, preserving graph
  order and conflict decisions while avoiding a full edge scan per component.
- The instrument profile declares identifier/anchor retrieval, an issuer/maturity/rate
  composite key, and title retrieval partitioned by maturity and rate. Missing issuer
  LEIs do not silently fall back to issuer names. Large exact-key groups still consume
  pair budgets; compressed scored retrieval buckets are not part of this change.
- Fixed-decimal evidence comparisons accept leading-dot values such as `.625`
  without floating-point conversion. Malformed values and out-of-tolerance conflicts
  remain rejected or reported under the existing contracts.

Exact registry lookup and review-gated promotion remain unchanged. Profile bytes,
operator IDs, canonical-view provenance markers, and dependent artifact hashes change;
old and new workbench artifacts are not claimed byte-identical across that migration.
