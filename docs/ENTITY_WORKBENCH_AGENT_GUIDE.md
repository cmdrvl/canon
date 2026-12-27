# canon entity — agent guide

How an agent (or operator) takes a CSV of names to a reviewed registry
proposal with `canon entity`, without reading
[`PLAN_ENTITY_WORKBENCH.md`](PLAN_ENTITY_WORKBENCH.md). The plan is the
specification; this is the how-to. If they disagree, the plan wins.

Boundary reminder ([`IDENTITY_ARCHITECTURE.md`](IDENTITY_ARCHITECTURE.md)):
the workbench produces *proposals*. Runtime lookup stays exact-match against a
reviewed, versioned registry. Nothing below loosens that.

## Start an evidence session

For a new registry, initialize the session and registry together:

```bash
canon session init \
  --goal "dedupe BDC borrowers" \
  --registry registries/organisations \
  --work-dir work/bdc-session \
  --registry-id organisations \
  --prefix ORG \
  --zero-pad 6
```

This creates `registry.json`, an empty `aliases.json`, and an append-only
session manifest under `work/bdc-session/.canon/entity/publications/v1`.
`canon registry lint registries/organisations` and
`canon registry next-id --registry registries/organisations` are useful
follow-up checks; an empty registry correctly leaves exact lookup unresolved.
Repeat the same command to get an idempotent `already_initialised` result.
Changing the goal or registry id for an existing work directory is refused;
use a new `--work-dir`. If the registry already exists, `--registry-id`
and `--prefix` are only needed when you want to check the requested registry id.
The next session steps are `canon session ingest` for observations and
`canon session assert` for typed evidence.

## Ingest observations

Append one observation JSON object per line to the session. The file may be
replaced with `-` to read JSONL from stdin:

```bash
canon session ingest work/bdc-session observations.jsonl --emit json
cat observations.jsonl | canon session ingest work/bdc-session - --emit json
```

When an Evidence Machine hands Canon a payload, verify the raw bytes before
projection. The artifact and receipt are local JSON documents; Canon does not
call the Evidence Machine or any other network service:

```bash
canon session ingest work/bdc-session sponsors.payload.json \
  --rows-field rows --column-map sponsors.map.yaml \
  --artifact sponsors.artifact.json --receipt sponsors.receipt.json --emit json
canon session ingest work/bdc-session observations.jsonl \
  --expect-digest blake3:<64-hex-digits> --emit json
```

The observation map names `obs_id`, `entity_type`, `surface`, optional `keys`,
`attrs`, and `context` columns, plus a `source` map. It may declare
`origin_template: "deal:{deal_cik}"` and `primary_key: [obs_id]`; a row's own
`row_hash` is retained, otherwise the declared primary-key values are retained
as `source.row_key`. The verified artifact adds `artifact_id`, `result_digest`,
`sensitivity`, and (when supplied) `receipt_digest`; payload `catalog_key` and
the source-column map are retained verbatim.

Each row requires `obs_id`, `entity_type`, `surface`, and
`source.channel`. `keys`, `attrs`, and `context` are optional objects whose
values must be scalar or null. Accepted rows are stored in deterministic,
content-addressed observation shards. A malformed row is reported with its
line, rejection code, and `fix`, while other rows are still appended; exit 1
means at least one row was rejected. Repeat an exact ingest to receive
`accepted=0` and an `already_present` count without creating a new generation.
Ingest trims only ASCII whitespace around required text fields; a surface such
as `` `tick` `` is retained as-is.

## Assert evidence

Append typed evidence assertions to the same session, from a JSONL file or
stdin:

```bash
canon session assert work/bdc-session evidence.jsonl --emit json
cat evidence.jsonl | canon session assert work/bdc-session - --emit json
```

Evidence Machine query results can use the same verified artifact/receipt path.
For a rows payload, the assertion map names `type`, `left`, `right`,
`asserted_by`, `basis`, and `source` columns. `--expect-digest` alone is also
valid and binds the verified payload digest into evidence provenance. A missing
map column, a byte mismatch, an unknown artifact schema, or a non-complete
receipt refuses before the session stream is changed.

Short assertion rows compile into the existing `canon.evidence.v1` record:

```json
{"type":"name_equivalent","left":"obs-a","right":"obs-b",
 "basis":{"rule":"casefold+strip_punct","left_value":"A, LLC","right_value":"A LLC","steps":["casefold","strip_punctuation"]},
 "source":{"channel":"script","id":"goldset:1","locator":"row:4","content_hash":"blake3:<64 hex>"},
 "asserted_by":"script:goldset"}
```

The supported types are `same_key`, `same_slot`, `attribute_agreement`,
`name_equivalent`, and `asserted_alias` (positive pair support), `distinct`
(a hard cannot-link requiring `basis.authority`), and `related` (a contextual
pair relation requiring `basis.relation` and `basis.subject`). `asserted_alias`
requires a locator and content hash for non-human asserters. Place types
(`same_parcel_id`, `same_apn`, `address_canonical_match`, `point_in_parcel`,
`footprint_overlap`, `deed_chain_link`, `assessor_corroboration`, and the vetoes
`conflicting_authoritative_apn`, `disjoint_parcels`, `grain_mismatch`) and the
`located_on` / `contains_unit` relations are described under
[Places](#places-grains-place-evidence-and-hierarchy). Complete
`canon.evidence.v1` records are accepted as well. Rows are canonicalized and
stored in the `entity-session-evidence` publication stream; malformed rows are
reported individually with line, code, message, and fix while valid rows are
still appended. Exit 1 means at least one row was rejected.

For reviewed decisions, use `canon session assert SESSION --adjudications decisions.yaml`:

```yaml
schema_version: canon.session.adjudications.v1
asserted_by: human:reviewer
decisions:
  - id: recorded-alias
    type: asserted_alias
    left: {observation_id: obs-a}
    right: {surface: "A, LLC", entity_type: organisation}
    rationale: The signed amendment identifies the spelling as an alias.
    citations: ["amendment:page-4"]
```

A selector takes one exact observation ID or surface and can constrain the
entity type. A surface must select exactly one row. Use an observation ID
when a spelling appears on multiple rows. `distinct` records a reviewed veto.
`related` requires a `relation` and points from left to right. Canon records
the document digest and decision ID alongside the supplied citations.
Invalid or ambiguous decisions refuse the document before append. Run
`solve` to spot conflicting incumbent IDs before any registry commit.

## Solve a session

Use a declared rule table to classify exact observation nodes as tier A, tier B,
review, standalone, or contradiction:

```bash
canon session rules init --out session-rules.yaml --emit json
canon session rules validate session-rules.yaml --emit json
canon session solve work/bdc-session --rules session-rules.yaml --emit json
```

The solve reads the committed observation and evidence generations, performs
exact registry lookup for incumbents, and publishes `solve/solve.json` in the
`entity-session-solve` stream. A shared authoritative key or asserted alias is
tier A. Tier B needs the declared number of distinct eligible evidence types
and independent source lineages from that eligible evidence. An ineligible
similarity assertion contributes neither an evidence type nor a lineage.
Missing corroboration stays in review. `distinct`
is a contradiction, `related` is reported as context and never joins a
cluster, and a node with no positive evidence remains standalone. A proposed
cluster that would merge the endpoints of a recorded relationship reports
`related_not_same`, including when a third alias connects the endpoints.
A review-only edge to an incumbent cannot attach an extra spelling to an
accepted cluster. Solve exit 0
means the deterministic artifact completed even when it reports review or
contradiction outcomes.

The minimum rule table shape is:

```yaml
version: canon.entity.session.rules.v1
keys:
  cik: {authoritative: true, single_valued: true}
  lei: {authoritative: true, single_valued: true}
  ticker: {authoritative: false, single_valued: false}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
  required_evidence_types: []
standalone:
  mint_when_authoritative_key: true
guards:
  max_cluster_surfaces: 50
incumbent_attach:
  name_equivalent_steps: [casefold, strip_punctuation, collapse_whitespace]
```

#### Conditional key conflicts

If a device can be reissued a serial, keep the serial single-valued by
default and identify the authoritative key that justifies a change. Replace
the `keys` section above with the following example.

```yaml
keys:
  serial: {authoritative: true, single_valued: true, unless_shared_key: unit_id}
  unit_id: {authoritative: true, single_valued: false}
```

Rows `(S1, U)` and `(S2, U)` share an authoritative `unit_id`. An extra
row carrying `S1` without `U` leaves the cluster in `key_conflict`, even
if another row has the same spelling. Rows without a serial cannot supply
the missing proof. The exception adds no support and cannot cancel a
`distinct` or a conflict on another key.

Solve reports `key_pairings` by accepted cluster and key namespace. Commit
retains the shared key on each new serial alias under `session_authority`.
When a later session adds a different serial, the earlier aliases must
carry the matching pairing. A registry that only lists serials and unit IDs
separately cannot establish this. Ordinary exact lookup stays the same.

#### Standalone observations

For a standalone surface with authoritative identifiers from a multi-valued
namespace, opt in under `standalone.allow_multi_valued_authoritative_keys`.
The namespace must be declared authoritative and multi-valued for the entity
grain. Canon can mint a clean singleton and write its uncontested keys as
aliases. Shared or already claimed keys cannot authorize this standalone path.

`standalone.mint_when_min_lineages` is a separate opt-in for recording an exact
spelling under an operator policy. Supply a positive minimum and, if
needed, `standalone.exclude_surface_patterns`, a list of regular expressions.
Copied origins count together. Open reviews, contradictions, cannot-links and
relation edges block this standalone path. A decision reports
`standalone_lineage_policy` and tier `POLICY` so its closure identifies the
authority. This policy never joins different spellings.

## Commit accepted session clusters

Commit writes accepted clusters into the registry bound by the session:

```bash
canon session commit work/bdc-session --next-version 0.1.0 --emit json
# or: canon session commit work/bdc-session --bump patch --emit summary
```

The commit is a bounded local registry transaction. It derives the canonical
type from the session kind, mints one ID per accepted cluster, writes exact
surface and authoritative-key aliases, and publishes `commit/commit.json` in
the `entity-session-commit` stream. Review, contradiction, standalone, and
incumbent clusters are reported in `skipped`; no human gate is required.
Every minted row carries a stable `outcome_ref` and `closure_hash`. A changed
observation, evidence, solve, or registry snapshot is refused as stale before
any registry write. Repeating the same solve against its committed version is
an `already_committed` no-op.

If commit reports that a saved Tier B solve needs recomputing, run
`canon session solve` with the original rule table, then review the updated
result before committing. Previously committed IDs remain available in their
versioned registries.

To accrete into an existing registry, initialize the next session with the
same `--registry` directory rather than seeding a second copy:

```bash
canon session init --goal "day two aliases" \
  --registry registries/organisations/ --work-dir work/day-two \
  --entity-kind organisation
canon session solve work/day-two --rules rules.yaml
canon session commit work/day-two --bump patch --emit json
```

An accepted cluster with one incumbent ID attaches only new exact surfaces to
that ID and reports them under `attached[]`; it does not mint a duplicate.

### Registry memory: known review and vetoes

Session commits keep review memory beside the exact lookup aliases in the
registry. The `_escrow/pending.jsonl` sidecar records tier-C reviews and open
contradictions; a later solve reports a matching item as `known_pending` with
its stable `escrow_id` and increments `review_known` instead of presenting it
as a new question. A later accepted A/B cluster or a decided relation clears
the matching pending item in the same commit.

Reviewed `distinct` assertions write canonical `CannotLinkFact` rows to
`_escrow/cannot_link.jsonl`. Future solves load those rows as hard anti-merge
constraints: a positive edge that crosses a veto is reported as
`contradiction` with reason `registry_cannot_link`, and commit skips it without
minting or attaching either side. Both sidecars are deterministic JSONL and
are checked by the normal registry lint command; they are memory, not runtime
fuzzy matching, and do not change exact lookup.

### A reviewed `distinct` on two rows that something joins

Rows joined by positive evidence (a shared authoritative key, agreeing
attributes, a name equivalence, an alias nobody reviewed) and also vetoed are a
`contradiction`. A `distinct` assertion with `basis.authority: reviewed` on that
pair settles it:

```json
{"type":"distinct","left":"obs-a","right":"obs-b",
 "basis":{"authority":"reviewed"},
 "source":{"channel":"human","id":"review:1"},"asserted_by":"human:reviewer"}
```

Assert it, solve again, and:

- The component is split into one cluster per side, and there is no
  contradiction and no `needs_human` frontier item for it.
- Each side gets the outcome its own rows earn:

  | Side | Outcome | Reason |
  |------|---------|--------|
  | Several rows with tier A or B evidence among them | `accepted` | `tier_a` or `tier_b` |
  | One row with its own authoritative key (`mint_when_authoritative_key`) | `accepted`, so commit mints it | `single_keyed` |
  | Already answered by the registry | `accepted` or `resolved_existing` | as for any cluster |
  | Its only key was the shared one | `standalone` | `shared_key_ambiguous` |
  | Otherwise | `standalone` | `reviewed_distinct` |

- A value of an authoritative or `commit.key_namespaces` key carried on two
  sides, by any of their rows, is listed under `ambiguous_keys` with
  `entity_type`, `namespace`, `value`, `surfaces`, `decided_by` and
  `evidence_ids`. It is removed from every cluster's `keys` and is evidence for
  neither side.
- Commit writes no alias for an ambiguous value, so exact lookup leaves it
  unresolved, and writes no `standalone` side. A role-scoped alias across the
  reviewed pair is not written either.
- The cannot-link fact in `_escrow/cannot_link.jsonl` names each side by a value
  no other cluster carries (else by its spelling), and carries `ambiguous_keys`
  and `decided_by`. Later sessions on that registry keep the two apart and
  neither join rows by an ambiguous value nor write it. If they restate the
  positive evidence without the review, the pair is a `registry_cannot_link`
  contradiction. `canon registry correct` with `remove_cannot_link` is how the
  decision is undone.

Every member of the component must be placed by a review: a `reviewed`
`asserted_alias` puts two members on one side, and every two sides need a
reviewed `distinct`. It stays a `contradiction` when a member's side is not
determined, when the reviews disagree (a pair both reviewed `distinct` and
reviewed as one), or when the component is larger than
`guards.max_cluster_surfaces`. A reviewed `asserted_alias` does **not** override
a derived veto: two members with a veto between them cannot be on one side. A
contradiction over conflicting attributes is settled only by splitting, or by
correcting the source rows.

It also stays a `contradiction` when a bound registry already answers the two
sides together: canon does not remove a committed entry on its own.
`conflict_reasons` says `shared_key_in_registry` when it answers a value they
share, and `registry_answers_both_sides` when their spellings or keys resolve to
one ID. Detach the entry with `canon registry correct`, then solve again. This
applies to sides that positive evidence joins; a reviewed `distinct` with no such
evidence changes nothing in the solve.

### Role relations

An observation whose `context` carries a `role` and the thing the role is held
on (`deal_id`, `loan_id` and the like) yields a relation from the observed party
to that object. Solve lists it under `relations`, and commit writes it to
`relations.jsonl` beside the registry. A relation never merges two ids.

The engine knows four roles: `sponsor`, `guarantor`, `borrower` and `trustee`
(`sponsor_of` and so on). A domain adds its own in the rules file, each with the
relation name it writes:

```yaml
roles:
  servicer: servicer_of
```

A role that is neither built in nor declared yields no relation. A declared
role cannot reuse a built-in role or relation name. Its facts are written under
the vocabulary `canon.entity.session.declared_roles`, so a later session reads
them as role relations without the rules that declared them.

### Keys in the registry

Commit writes each accepted cluster's authoritative key values as exact aliases
of its ID, one mapping file per namespace: the registries map's `key_file`, or
`keys.<namespace>.json` when the map names none (created when absent). Each
entry has rule id `SESSION_KEY_<NAMESPACE>` and an `external_global_id`
namespace, so plain lookup of a CIK or LEI returns the canonical ID. Namespaces
the rule table does not mark authoritative are written only when listed:

```yaml
commit:
  key_namespaces: [ticker]
```

A row whose surface is already an ID's name and which carries an authoritative
key is accepted as `incumbent_keyed`: the existing ID gains the key and no
spelling or ID is added. A key value that already means a different ID (another
namespace's value, or a name) is skipped as `key_alias_collision`; the skip's
`detail` names both entries, the rest of the cluster is still written, and
nothing is shadowed. A name that belongs to one ID and a key that belongs to
another is an `incumbent_conflict` and writes nothing.

```bash
canon registry export --registry registries/organisations/ \
  --format key-crosswalk --out crosswalk.csv
```

The crosswalk has one row per canonical ID that holds a key and one column per
key namespace present; several values of one namespace are joined with `;` in
sorted order. It lists only keys committed through a session.

To give an agent bounded context for one ID, export entity cards from the same
registry:

```bash
canon registry export --registry registries/organisations/ \
  --format entity-card --out cards/ --id ORG-001 --max-bytes 4096
```

Each `<id>.json` card carries the exact registry identity, display names and
keys, part-of and unit relations, reviewed distinct counterparts, retired
successor information, and founding evidence when present. `--max-bytes`
records every dropped field in `truncated`; it never drops the ID, kind,
registry, status, successor, primary name, authoritative keys, part-of, or
evidence.
Registry aliases can also be attached in a separate atomic JSONL batch:

```bash
canon registry add-entries --registry registries/organisations/ \
  --from aliases.jsonl --bump patch --emit json
```

Each `aliases.jsonl` line has `canonical_id`, `alias_file`, `input`, and
`rule_id`. Unknown IDs and aliases owned by another ID refuse the whole batch;
aliases already owned by the requested ID are no-op skips.

## Handing a commit to the publisher

`session commit` writes the registry directory; canon never uploads it. The receipt tells the driver exactly what to publish. Read it per registry, under `registries[]`:

- `base` and `new`: `{version, content_hash, package_digest}` before and after the commit. Keep `new.content_hash`; pass the previous one back as `--expect-base` on the next commit, and a directory that moved underneath you refuses with `base_moved` before anything is written.
- `changed_files`: the files whose bytes differ, each with `change` (`added`, `modified`, `removed`) and both hashes. Sidecar-only changes (`_escrow/`, `_anchors/`, `relations.jsonl`) appear here too; upload these, not the whole tree.
- `closures`: one `{outcome_ref, closure_hash, ref}` per entry the commit wrote. Store `ref` (`firms:ORG-002@1.0.1#blake3:...`) next to the downstream record; `canon registry identity --ref <ref>` later says whether it is `current` or `superseded`.
- `export_command`: the argv that builds the served `<version>/search.sqlite` for the new version.

A repeat of the same commit, or one with `nothing_to_commit`, shows `base` equal to `new` and empty `changed_files` and `closures`: there is nothing to publish.

## Where does the session stand

One call answers it, without opening any artifact file:

```bash
canon session status work/bdc-session --emit json
# add --rules rules.yaml to also detect rule drift against the recorded solve
```

`canon.entity.session.status.v1` reports the session and its registry, the log
(observations, observation shards, unreceipted observations, evidence by type), the recorded solve
(`present`, `stale` with `stale_reasons` of `new_observations`, `new_evidence`,
`rules_changed` or `registry_changed`, and the tier counts exactly as the solve
recorded them), the commit state (last version, minted IDs, aliases attached,
accepted clusters still uncommitted), the 20 `top_unresolved` review pairs and
standalone surfaces ranked by how often they were observed, and one
`next_command`: the solve when it is stale, the commit when accepted clusters
are uncommitted, otherwise `null` (nothing pending). It only ever names a
command that exists.

A session with no solve is a normal answer (`solve.present: false`, exit 0). A
directory that is not a session is a refusal (exit 2). Status computes and
prints; it never writes a file, and the counts restate the solve, not a quality
measure. Rule drift is only reported when `--rules` names the file, because the
session does not store the rules path. Rejected rows from a past ingest are not
persisted, so status does not list them.

## Explain a session result

Use the recorded solve and evidence streams to inspect one observation, exact
surface, or cluster without opening artifact files:

```bash
canon session explain work/bdc-session r8 --emit json
canon session explain work/bdc-session 'surface:Medline Borrower, LP' --emit summary
canon session explain work/bdc-session 'cluster:<DIGEST>' --emit json
```

`canon.entity.session.explain.v1` reports the target node, its observations,
lineages, keys, cluster outcome and tier, every touching evidence edge with its
asserted-by and basis fields, contradictions, relations, and concrete
`to_move_up` conditions in rule-table terms. A stale solve is marked
`stale:true` and does not present its old cluster as current. Use
`canon session solve <SESSION> --rules <RULES.yaml> --what-if <EXTRA.jsonl>`
to evaluate additional observation/assertion rows in an isolated copy; it
returns only changed edge states and rejected rows and never changes the source
session.

### Compare observations within a declared scope

For sessions derived with 0.29.0, rerun derive with the same inputs and profile, then solve again before commit. Check that `rejected_assertions` is zero. A replay counts existing records in `already_present`. Check the actual contradiction count and the evidence IDs in `session explain` for a pair with positive support and a veto.

In a session derive profile, add `attribute_conflict` to `evidence.cannot_link` with a single `params.scoped` JSON string. This rule compares observations before name blocking. Each row must pass every filter independently and have a complete group, a comparable date window and an origin. The following example compares percentage values at the same instant.

```yaml
- op: attribute_conflict
  params:
    scoped: >-
      {"version":"canon.session.scoped_conflict.v1","id":"terms",
       "group_by":["/context/book","/attrs/currency"],
       "when":{"/context/status":"open"},"time":{"kind":"instant","field":"/context/as_of"},
       "field":"/attrs/quote","ignored":["unknown"],
       "comparison":{"kind":"minimum_bps","minimum":50,"unit":"percent"},"max_pair_checks":10000}
```

The minimum includes equality. Units are `percent`, `fraction` and `basis_points`. For categories use `{"kind":"disjoint","groups":[["a","b"],["c"]]}`. Use `{"kind":"interval","start":"/context/from","end":"/context/until"}` for half-open windows. Only overlapping windows of equal precision qualify. A conflict produces a distinct assertion with the two observation IDs, origins, windows, values and comparator. The report gives eligible and excluded row counts, compared and conflicting pairs, and unresolved inputs. Exceeding the work limit refuses the derivation.

### Inspect relationship witnesses

Copy the [supplier relationship profile](../scripts/entity_sessions/supplier_relationships.yaml)
to the working directory. This example binds a customer's local identifier to
the exact pair of directory and jurisdiction recorded in the registry.

```bash
canon session rules init --out rules.yaml
canon session init --goal "Inspect supplier links" --registry registry --work-dir review --registry-id suppliers --prefix ORG --zero-pad 4
canon registry mint --registry registry --canonical-type organisation --with-alias aliases.json=LOCAL-7:CUSTOMER_KEY --scope dataset=buyer-book --scope jurisdiction=US
cat > links.jsonl <<'JSONL'
{"obs_id":"january","entity_type":"organisation","surface":"Red Cedar Supply","context":{"role":"supplier","customer_name":"Maple Stores","customer_key":"LOCAL-7","customer_directory":"buyer-book","customer_jurisdiction":"US","filing_date":"2025-01-03"},"source":{"channel":"file","id":"register-january","ancestry":{"status":"known","origin_source_ids":["buyer-register"]}}}
{"obs_id":"missing-scope","entity_type":"organisation","surface":"Red Cedar Supply","context":{"role":"supplier","customer_name":"Maple Stores","customer_key":"LOCAL-7","customer_directory":"buyer-book"},"source":{"channel":"file","id":"register-march"}}
JSONL
canon session ingest review links.jsonl
canon session solve review --rules rules.yaml --emit summary
canon session explain review january --relationship-profile supplier_relationships.yaml
canon session explain review missing-scope --relationship-profile supplier_relationships.yaml
```

The first `neighborhood.paths` entry names the registered customer, the
registry snapshot, and the original January observation. The second lookup
reports `missing_scope` and an unknown date. Keep a date as an observed
instant unless the source records an actual interval. Observations in January
and March do not establish participation in February. A declared interval has
its own start and end fields in the profile.

Each rule names its subject kind, relation, direction and optional role. The
`when` map selects source rows using exact values from `context`, `attrs`,
or `keys`. Use `observation_id` to retain a reference to a neighbor row
whose identity is uncertain. A `scoped_key` uses a declared registry rule
and all supplied scope dimensions. `canonical_id` uses a recorded ID in the
registry bound to the named kind. Missing, ambiguous, superseded and
restricted endpoints supply zero grounded paths for discovery. Inspecting
an observation also shows recorded typed relations it participates in.
Populate `subjects` with established registry IDs or scoped keys to see
stored relations for those IDs, including links from earlier sessions.
The relationship view reads the snapshots pinned by the solve and writes
zero registry entries.

The profile sets `max_posting_size`. An overloaded relationship posting is
reported with its degree omissions before any candidate expansion.
`max_paths` caps the displayed paths for the selected seed.

### Find alternate spellings from shared relationships

To examine one additional committed edge from a grounded neighbor, add `bridge: {relation: member_of, direction: outgoing, closures: exported}` under `discovery`. Set `role` when the edge carries a role. Supply the directory written by `session export --format evidence-closure`. Relative paths resolve from the profile. Canon checks the closure digest, outcome, endpoints and source evidence IDs. Missing, restricted or recursive closures and paths outside the observation window supply no candidates. The extra hop uses the same pair budget and supplies only review candidates.

Continue the supplier example in the same directory. Each neighbor ID has two
scoped spellings, and the two suppliers use different names and customer keys.

```bash
canon registry add-entry --registry registry --alias-file aliases.json --canonical-id ORG-0001 --input LEGACY-7 --rule-id CUSTOMER_KEY --scope dataset=buyer-book --scope jurisdiction=US
canon registry mint --registry registry --canonical-type organisation --with-alias aliases.json=LOCAL-9:CUSTOMER_KEY --scope dataset=buyer-book --scope jurisdiction=US
canon registry add-entry --registry registry --alias-file aliases.json --canonical-id ORG-0002 --input LEGACY-9 --rule-id CUSTOMER_KEY --scope dataset=buyer-book --scope jurisdiction=US
cat > more-links.jsonl <<'JSONL'
{"obs_id":"cedar-9","entity_type":"organisation","surface":"Red Cedar Supply","context":{"role":"supplier","customer_key":"LOCAL-9","customer_directory":"buyer-book","customer_jurisdiction":"US","filing_date":"2025-01-03"},"source":{"channel":"file","id":"buyer-register"}}
{"obs_id":"northwind-7","entity_type":"organisation","surface":"Northwind Trading","context":{"role":"supplier","customer_key":"LEGACY-7","customer_directory":"buyer-book","customer_jurisdiction":"US","filing_date":"2025-01-03"},"source":{"channel":"file","id":"vendor-directory"}}
{"obs_id":"northwind-9","entity_type":"organisation","surface":"Northwind Trading","context":{"role":"supplier","customer_key":"LEGACY-9","customer_directory":"buyer-book","customer_jurisdiction":"US","filing_date":"2025-01-03"},"source":{"channel":"file","id":"vendor-directory"}}
{"obs_id":"sibling-7","entity_type":"organisation","surface":"Copper Works","context":{"role":"supplier","customer_key":"LEGACY-7","customer_directory":"buyer-book","customer_jurisdiction":"US","filing_date":"2025-01-03"},"source":{"channel":"file","id":"vendor-directory"}}
JSONL
canon session ingest review more-links.jsonl
canon session derive review --profile organization_context_review.yaml
canon session solve review --rules rules.yaml
canon session frontier review --include-candidates --limit 10
canon session solve review --rules rules.yaml --relationship-profile supplier_relationships.yaml
canon session frontier review --include-candidates --limit 10
canon session explain review northwind-7 --relationship-profile supplier_relationships.yaml
```

Use the [organization context review profile](../scripts/entity_sessions/organization_context_review.yaml)
for the names-and-slots baseline above. The graph adds the Cedar and Northwind
pair with `basis.method: relationship_overlap` and two scoped customer witnesses.
Copper shares one neighbor and falls below `min_shared_neighbors`. A common parent
or shared service provider alone is likewise insufficient.

The profile sets the work cap in `max_pair_checks` and reserves `review_slots`
for graph-only candidates within the frontier's `--limit`. Use
`overlap: jaccard` for unweighted overlap at the same caps. The weighted mode
counts each matched canonical neighbor once and weights rarer postings more.
`relationship_discovery` in the solve reports suppressed postings, comparisons,
eligible pairs before the candidate cap and whether the work cap was reached.
It hashes the profile used on that solve. Each frontier basis cites observation
and witness IDs for its supporting paths. Query those observations with
`session explain --relationship-profile` to see source provenance and scoped
registry bindings. Rerun solve after updating a bound registry so review uses
the new relationship bindings.

The frontier asks for independent corroboration. For example, a separately
obtained incorporation record can supply the same authoritative registration
key on both observations, or independent sources can supply the eligible
evidence types in the solve rules. Add that evidence with `session ingest` or
`session assert`, respectively, then rerun solve. The relationship suggestion
has no tier authority, even when restated by a different reviewer.
For exact replay, use the registry's declared scope policy. The example
requires scoped queries for its customer identifiers. When subject and
neighbor grains differ, bind each grain to its own registry so the subject
registry can keep its own lookup policy.

## What is still unresolved: the frontier

`session frontier` states what the recorded solve still leaves open, as data. It
does not choose the next action; a driver does that.

```bash
canon session frontier work/bdc-session --emit json
canon session frontier work/bdc-session --seed-entity 'Beacon Sponsor LLC'
canon session next work/bdc-session        # the same data, one line per fact
```

`canon.entity.session.frontier.v1` is bound to `solve_hash` and refuses
(`stale_solve`, exit 2) when observations or evidence changed after the solve.
It lists:

- `coverage`: per key family (`name` or a key namespace) and source, how many
  distinct surfaces were `attempted`, `supported` (in an accepted or
  resolved-existing cluster), `conflicted` (in a contradiction) or `unresolved`.
- `unresolved_keys`: authoritative key values on one surface with no partner,
  and key values inside a contradiction.
- `components`: review items grouped by what is missing. `needs_independent_origin`
  (a second origin; two observations whose origins overlap count as one),
  `needs_second_evidence_type`, `needs_required_evidence_type` (the active rule
  requires a particular evidence kind) and `needs_human`
  (contradictions and oversized clusters). Each group reports `items`,
  `surfaces`, `observation_count` and `settles_with`, the evidence types that
  would move its items up. `settles_with` is conditional on that evidence
  existing; an empty frontier does not say the residue is irreducible.
- `terminal`: standalone surfaces with no positive evidence and dangling evidence.
- `history_requests`: for a review pair `same_slot` could settle, the prior
  observations it would need: the shared context (for example deal, loan, role)
  and the earliest as-of date as `before`. Fetch them however you like and ingest
  them as ordinary rows.

`--seed-entity` restricts all of this to one entity's neighbourhood (its cluster,
the surfaces linked by `part_of`, and role-marked surfaces that name it) and adds
a `seed` block: authoritative namespaces still missing per entity, spellings
still in review, units with no `part_of` evidence, and the history needed.
Nothing here names a command; rejected ingest rows are not persisted, so they
are not part of the frontier.

**Several workers.** Either split the work with no coordination, or lease it:

```bash
canon session frontier work/bdc-session --shard 0/4 --limit 20 --emit json
canon session frontier claim work/bdc-session --worker w1 --limit 5 --ttl-secs 900
canon session frontier release work/bdc-session --claim-id <CLAIM_ID>
```

Shards `0/N` to `N-1/N` are disjoint and together hold the whole frontier.
`claim` never hands out an item under another live lease, even after a new
solve; a lease ends when released or when its TTL passes. Each `work_items`
entry carries the surfaces, a bounded set of observations, incumbent candidates,
existing evidence, cannot-link vetoes and `needed_evidence_kinds`. A lease
follows the item's content: once new evidence and a solve change an item, it has
a new id that another worker can claim.

### Ask for evidence under a budget

Read `work_items[].requirements` to see which kinds and origins counted. Each
alternative is a complete route through the policy. For example, a third
eligible kind might satisfy one branch while a third independent origin
satisfies another. The component can still have a veto. Compare the same
requirements under `explain.to_move_up` and in a claim.

For an optional plan, save a local file such as `guide.json`.

```json
{
  "version": "canon.session.guidance.v1",
  "budget": {"unit": "credits", "total": 5, "reviews": 2, "work": 4},
  "capabilities": [
    {"id": "archive", "kind": "same_slot", "grain": "organisation",
     "authority": "sourced", "unit": "credits", "cost": 3}
  ]
}
```

```bash
canon session frontier work/bdc-session --guidance guide.json --limit 5
```

The driver supplies available facts and keeps its credentials. A capability
can also specify `scope`, `from`, `through`, `restrictions` and an `unavailable`
reason. Unknown costs prevent planning. Include actual charges in `attempts`
with a unique `id`, `request_id`, `capability_id`, `unit`, `spent` and `status`
(`failed`, `unavailable` or `returned` with `evidence_ids`). Use the original
total when replaying attempts. To persist attempts, include the `worker` and
`claim_id` from the active claim and run
`canon session frontier record work/bdc-session --guidance guide.json`.
The next guided frontier reads the history automatically. Replaying the same
attempt ID and payload adds no charge. A changed payload under that ID fails.
Record the attempt before releasing its claim.

To preview an answer, add a `scenarios` array with the `request_id`, an `outcome`
label, `authority` set to `sourced`, an ISO date in `as_of`, an `independent`
boolean and ordinary pair assertions in `facts`. Use `unanswered` with no facts
for a missing answer. The work limit bounds the number of previews. Supply
actual evidence through `assert` or `ingest`, then solve again. Omit `--guidance`
for the ordinary queue.

To compare answers, provide two named scenarios for the same request.
The plan reports whether their projected decisions differ. To test two
complementary facts, include the second request ID in `with_requests` and
both assertions in `facts`. The plan charges both actions and counts shared
review work once.

For relationship discovery, set `discovery.expand_accepted_neighbors: true`
and point `neighbor.observation_id` to the observed endpoint. A fresh solve
can use accepted neighbors with recorded supporting evidence. The path includes
the binding proof. A later veto can remove the path on re-solve.

## The evidence behind an outcome

`session export --format evidence-closure` writes the records a committed outcome
rests on, as local files `pack seal` can seal. Canon seals, uploads and indexes
nothing.

```bash
canon session export work/bdc-session --format evidence-closure --out out/closures
canon session export work/bdc-session --format evidence-closure --out out/one --outcome cmdrvl://canon/outcome/organisations/minted_id/<HASH>
pack seal out/closures            # one pack per commit
pack seal out/closures/<HEX>      # one pack per outcome
```

Each outcome gets `out/closures/<64 hex>/` with `closure.json` (the stored
manifest; its blake3 is the `closure_hash` written on the alias entry, relation
line or cannot-link record), `observations.jsonl` (the stored records plus their
`source_handles`; a handle the observation does not carry is `null`),
`evidence.jsonl` and `rules.yaml`. `out/closures/commit.json` is the stored
closure set. The JSON on stdout gives each closure's `sensitivity`: `public` only
when every input states `public`; an input with no stated sensitivity counts as
`unstated_inputs` and is never treated as public. A closure shows what canon
decided and on which records, not that the upstream source told the truth.

## How are these two linked?

```bash
canon registry export --registry REG --format link-evidence --from 'Fund Alpha Name' --to 'Adviser Spelling Inc'
canon registry export --registries registries.yaml --format link-evidence --from key:cik:10 --to 'Deal One'
```

The answer is the shortest chain of committed outcomes between the two, read from
the registry directories alone (delete the session directories and it is the
same). Alias, key and superseded-id entries are `identity` hops; a
`relations.jsonl` line is a `relation` hop with its relation name and is never
called identity. Each hop carries the `outcome_ref` and `closure_hash` it was
written under: export that closure with `session export` from the session that
wrote it, or look it up in a sealed pack. A hop that predates sessions has
`closure_hash: null`. Two look-alike names with no committed chain return
`chain: null, reason: no_committed_chain`; nothing is inferred from name
similarity. Across registries (`--registries`) only a relation line whose object
names another registry's id crosses between them.

## Corrections: merging two IDs that are one entity

A session never merges two existing IDs (a cluster with two incumbents is an
`incumbent_conflict` contradiction). A reviewer decides a merge, writes it as a
line, and `registry correct` applies it as a new registry version:

```bash
echo '{"op":"merge","survivor":"ORG-001","retired":"ORG-002","reviewer":"human:zac","evidence_ids":["evidence:blake3:..."],"reason":"same legal entity, CIK 1234567 on both"}' > merge.jsonl
canon registry correct --registry REG --from merge.jsonl --next-version 1.1.0 --rules rules.yaml --dry-run
canon registry correct --registry REG --from merge.jsonl --next-version 1.1.0 --rules rules.yaml --expect-base blake3:...
```

The retired ID keeps resolving, exactly, to the survivor: `canon rows.csv
--registry REG --column id` returns the survivor with rule_id
`SUPERSEDED_ID_ALIAS`. It is not found by search (`superseded-id` in the search
index) and is never minted again. Every re-pointed entry keeps the
`session_authority` it had; the correction adds its own closure
(`corrections.jsonl`, and the `SUPERSEDED_ID_ALIAS` entry), so
`registry export --format link-evidence` from the retired ID to a survivor
spelling returns a chain that includes it. A merge across a cannot-link, or
(with `--rules`) of two IDs with different authoritative keys, is refused;
without `--rules` the output says `key_check: not_run`. Rerunning the same file
is `already_applied`.

### Detach, split and removing a cannot-link

The same file and command take three more reviewer-written ops:

```jsonl
{"op":"detach","canonical_id":"ORG-000412","inputs":["Newmark Realty Capital"],"keys":[{"namespace":"cik","value":"1234567"}],"reviewer":"human:zac","evidence_ids":["..."],"reason":"..."}
{"op":"split","canonical_id":"ORG-000412","move":{"inputs":["Apex Capital LLC"],"keys":[{"namespace":"cik","value":"444"}]},"reviewer":"human:zac","evidence_ids":["..."],"reason":"two CIKs, two entities"}
{"op":"remove_cannot_link","left":"ORG-000412","right":"ORG-000977","reviewer":"human:zac","evidence_ids":["..."],"reason":"..."}
```

A **detach** takes a wrong spelling or key off the id; exact lookup of it is
unresolved afterwards, and registry memory holds a cannot-link against the id so
a later session does not re-attach it (it reports `registry_cannot_link`). A
**split** mints a new id for the moved entries and records a cannot-link between
the two ids; relations stay on the old id and are reported for you to move by
hand. Both refuse to take the last entry. **remove_cannot_link** is the only way
a cannot-link leaves memory (for example before a merge of two ids a split
separated). Every kept and moved entry keeps the `session_authority` it had;
the correction line carries its own closure and, for a detach, the closure of
each entry it removed, so earlier evidence stays reachable from
`corrections.jsonl`, which is append-only. Nothing in a session ever detaches or
splits on its own.

### Succession: one name, a chain of entities

When a company merges into another and the survivor takes its name, the two stay
two entities. Mint each CIK as its own id (rules `standalone.split_shared_names:
true` writes the shared name as an alias of neither), then record the succession
from the filing:

```jsonl
{"op":"supersede","superseded":"ORG-000412","successor":"ORG-000977","succession":"merged_into","effective_date":"1997-12-31","inputs":["Delta Holdings Corp"],"reviewer":"human:zac","evidence_ids":["..."],"reason":"the filing states the merger and its effective date"}
```

Both ids stay. Lookup of the old id or its CIK answers its own id with
`succession.superseded_by` and the `chain` to the active end; the listed names
move to the successor (a name that belongs to neither entity, as after `split_shared_names`, is written to the successor as a new alias carrying the correction's closure; a name another entity holds is refused), so the shared name resolves to the active holder only.
Supersede the active end to extend the chain; a name an earlier supersede placed on the old id (it carries the correction mark) follows to the new successor in the same correction without being listed again, while the old id's own original spellings stay unless listed. The date comes from the cited
filing; canon never infers one.

## Evidence Canon derives itself

`session derive` runs Canon's own entity operators over the observations and
appends their findings as evidence, so a session does not need a script to
assert name evidence:

```bash
canon session derive work/bdc-session --profile profile.yaml --strategy strategy.yaml
canon session solve work/bdc-session --rules rules.yaml
```

Which operator emits which evidence type:

| Operator in the profile | Evidence type | Counts toward tier A or B |
|---|---|---|
| `exact_view` on a normalised view | `name_equivalent` (`basis.steps` lists the view's steps) | yes (tier B) |
| `anchor_match`, `isin_cusip_arithmetic` | `same_key` | yes (tier A) |
| `anchor_conflict`, `attribute_conflict`, `protected_token_conflict` | `distinct` | vetoes a join |
| `string_similarity`, `tfidf_cosine`, `two_token_reversal`, `token_overlap` | `name_similar` | never |
| `date_transposed_digits` | `value_similar` | never |
| `numeric_within_tolerance`, `date_exact`, `categorical_match` | `attribute_agreement` (one record per pair listing every agreeing attribute) | yes, as one evidence type (tier B needs a second type or lineage by the rule table) |

**Attribute agreement.** Two rows that agree on declared attributes with no
shared key and no similar name produce no candidate by name, so declare an exact
blocking view over a composite of the attribute views
(`composite_key: {views: [maturity_date, investment_type]}`) and the support
operators on the attribute fields:

```yaml
evidence:
  support:
    - op: categorical_match
      params: {field: investment_type}
    - op: date_exact
      params: {field: maturity_date}
    - op: numeric_within_tolerance
      params: {field: par_amount, absolute: "0.05"}
```

`field` names a normalized view (or anchor) of the profile, so map the attribute
columns with `normalized_view_fields`. Values compare as scaled integers (no
floats); a value that does not parse is not agreement, a malformed tolerance is a
profile error. Derive writes ONE `attribute_agreement` record per pair, its
`basis.attributes` listing each agreeing field with both values and the
tolerance: three agreeing attributes are one evidence type, so they do not reach
tier B on a same-lineage pair, and an `attribute_conflict` on the pair still
vetoes. The default score of an attribute hit is 2,500 of 10,000 units
(`score_units` changes it, `"0"` disables the operator).

For a conjunction over observation attributes, keep the existing support
operators and add this to the profile's `evidence` mapping:

```yaml
  attribute_corroboration:
    required_fields: [maturity_date, par_amount]
    require_distinct_lineage: true
```

Derive emits one observation-scoped agreement only when every required field
agrees on the two cited rows. With the lineage condition enabled, each row must
have known, disjoint source origins. Candidate blocking and the solve rule
table still apply. The agreement carries one evidence type.

A normalized view can use `regex_replace:<name>` at a specific position in its
operator sequence. Declare the pattern and replacement in that view's
`regex_replacements` map. Use a distinct view for the original text and keep
lossy views as candidate signals unless reviewed evidence supports acceptance.
`strip_footnote_marks` can appear twice, for example around
`strip_security_tail`. The existing `unicode_fold` folds common Latin accents.

**Shared slots.** A support operator `same_slot` with
`params: {slot_fields: "deal_id,loan_id,role"}` makes `derive` write a
`same_slot` record for two observations of one entity type, from different
lineages and with different spellings, whose listed fields are all present and
equal. Each field is read from `context`, else `attrs`; values are compared
trimmed, with runs of whitespace collapsed, ignoring case. A blank or
placeholder field writes nothing. A slot held by more than 50 observations of
one type is skipped and counted in `slots.oversized_slots_skipped`. Only
`derive` runs this operator; `entity run` does nothing with it and warns.

**Person and trust names.** Declare a normalized view with the `person_name`
operator and derive treats people differently from organisations:

```yaml
normalized_views:
  person:
    operators: [person_name]
prepare:
  normalized_view_fields:
    person: surface
```

- The session's registries must map the kinds you use (`person`, `trust`,
  `unknown` ...); ingest refuses an unmapped `entity_type`.
- An observation whose `entity_type` is `unknown` (or empty) is classified from
  table-driven cues: a legal form is `org`; "Trust", "Revocable", "Estate of",
  "u/a/d", "dated" is `trust`; a single token that is a legal form or a
  generational suffix ("Jr", "LP", "Sr.") is a `fragment`. Anything else stays
  `unknown`: a name is never guessed into `person`. A declared type always wins.
- Fragments are rejected: never a node in evidence, listed in
  `names.fragments_rejected`, counted in `names.classified`.
- People are the observations declared `person`. They compare on parsed
  components (given, middle, family, suffix; "Last, First Middle Jr", honorifics
  dropped, family-name particles kept) and only when family and given name are
  equal: "Smith, John A. Jr." = "John A Smith Jr" = "JOHN A. SMITH, JR." is
  `name_equivalent` with listed `person:*` steps; a missing middle name on one side is
  equivalent with `person:middle_absent`; an initial against a full middle name
  ("A" and "Andrew") is `name_similar` for review; "A" and "B" is nothing; two
  different suffixes (Jr, Sr) are `distinct`, one absent suffix claims nothing.
  Generic exact-view and similarity hits between two people are deferred to this
  comparison (`names.generic_hits_deferred`).
- A trust that names a person in the session is listed in `names.trust_relations`
  as `trust_of`. Derive writes it as `related` evidence when solve can take it:
  the two observations are declared `trust` and `person` (see "Parties" below),
  or share one declared type. `names.trust_relations_written` counts those. For
  any other pair of types the relation is reported only, because solve refuses
  evidence between them. A trust and a person are never merged either way.
- No nickname table, no phonetic matching, no gender or ethnicity inference, no
  merge on a family name plus an initial. Two people can share a full name: name
  equivalence is one evidence type and the rule table decides what it accepts.

**Day two.** A new session whose rows share nothing with the first session's
still finds its spellings: derive also puts the registry's aliases in the rows
file (`origin: registry`, so the profile lists `origin` in
`prepare.provenance_fields`) and an `exact_view` hit between a new surface and a
registry alias is evidence to that alias, so the commit attaches the new
spelling to the first session's ID instead of minting a second one. Registry
rows are candidates only for the session's surfaces: a registry of 50,000
unrelated aliases adds work to prepare and index it, but no registry-to-registry
pair is generated or scored (`registry_candidates` in the output says so, and
`records_digest` is unchanged). `--no-registry-candidates` turns it off.
The rule table decides what is the same spelling: an `exact_view` hit to a
registry alias attaches only when the two spellings are equal after
`incumbent_attach.name_equivalent_steps` in the rules file (the template from
`session rules init` ships `[casefold, strip_punctuation, collapse_whitespace]`).
A rules file without that section still gets the evidence, but solve treats it
as a review item that needs a second lineage, which a registry alias cannot
bring, and nothing attaches.

`strip_legal_suffix` may be added to those steps; the template leaves it out. A
spelling that is equal only with it attaches only when every committed name in
that kind's registry with the same stripped form belongs to one ID. Otherwise it
stays in review with `missing:
unambiguous_incumbent_after_strip_legal_suffix`.

Similar is not equal: `Mode Purchaser` and `BGI Purchaser` produce
`name_similar` only and are never accepted, whatever the lineages. The profile
must put `source_row_id` in `prepare.provenance_fields` and use
`surface_key_fields` that make a surface of one observation (or a name view),
and it must declare `cannot_link` and `relation_hints` (the validator requires
them; derive runs no relation hint and lists them). The output lists records by
type and operator, the observations prepare rejected (by obs_id), and how many
hits crossed entity types. Running derive again adds nothing.

## The loop

```text
rows.csv -> [profile] -> entity run -> review export -> human decision
         -> review import -> audit -> promote -> apply
```

| Step | Command | Output |
|------|---------|--------|
| Pick a profile | `canon entity profile list` / `profile init <ID> --output p.yaml` | a profile YAML to edit |
| Run | `canon entity run rows.csv --profile p.yaml --strategy p.yaml --registry REG --work-dir wd --emit summary` | `wd/run/run.json`, `wd/solve/solve.json`, … |
| Export the queue | `canon entity review export wd/run/run.json --include all --emit json` (or `--emit csv`) | `canon_entity_review.v1` queue |
| Decide | fill each item's `decision`; items left blank are not imported | decided queue |
| Import | `canon entity review import queue.json --registry REG --next-version X.Y.Z` | new registry version |
| Audit | `canon entity audit wd/run/run.json --suite SUITE --emit json > audit.json` | audit artifact (see "Audit suites and gold labels") |
| Promote | `canon entity promote wd/run/run.json --audit audit.json --registry REG --next-version X.Y.Z` | registry knowledge for the audited run; refuses an audit that does not certify this exact run |
| Apply | `canon entity apply wd/run/run.json --rows rows.csv --registry REG --column COL --out out.csv [--allow-partial-output]` | rows with canonical IDs appended; refuses before writing if any row stays unresolved unless `--allow-partial-output` (then exit 1) |

Notes from running this loop:

- `review export` accepts the run (`run.json`) or its solve (`solve.json`).
  Exporting the run reads the items from the solve the run hash-binds and keeps
  the queue bound to the run, which is the artifact `audit` and `promote`
  certify. A solve that does not match the run's recorded hash is refused.
- `--artifact native-review` accepts `canon_entity_link.v1`, `canon_entity_run.v1`,
  `canon_entity_solve.v1`, and legacy v0 run/solve artifacts. A v1 run export
  follows its single hash-bound solve stage and binds the native review to the
  run hash; the exact solve version and hash stay in the review's upstream
  references. A direct solve export binds to that solve hash. The native review
  envelope remains `canon_entity_native_review.v0`.
- Import native decisions with `canon entity review import decisions.json
  --registry REG --next-version X.Y.Z --source-review review.json`. Cluster
  assignment requires an explicit `target_canonical_id`; import returns proposal
  patches and does not write registry truth.
- Alias proposals take `accept_alias` or `reject_alias` as their `decision`.
- A component whose positive-support edges contain a hard cannot-link is
  reported as state `contradiction` (reason `hard_cannot_link_constraint`),
  never merged and never promotable. By default the solver does not split it.
  To resolve numbered or lettered siblings deterministically, opt in with
  `solve: {hard_cannot_link: split_direct}` (see "Solver options" below).

## What the agent decides vs. what a human must

- Agent: extract observations, choose and author the profile, run the
  workbench, read evidence and explain output, prepare the decided queue for
  review.
- Human: new canonical IDs default to human review. Only an explicit
  `promotion.new_ids: auto_accept` strategy, backed by a passing frozen labeled
  audit, may stand in for that. No policy may accept a component containing a
  hard cannot-link.
- Nobody: matching at lookup time. It stays exact.

## Audit suites and gold labels

There are two different things called "suite"; know which one you need.

**1. The suite directory given to `entity audit --suite DIR`.** For a
`canon_entity_run.v1` / `canon_entity_solve.v1` artifact the directory may hold
a `manifest.json`:

```json
{"id": "my-suite", "version": "v1",
 "gates": [{"gate_id": "G01", "label": "artifact continuity", "passed": true,
            "expected": "v1_self_hash_valid", "actual": "v1_self_hash_valid"}]}
```

`gate_id` must be one of `G01`..`G15`, unique, with a non-empty label; a gate
with `"passed": false` makes the audit refuse with `E_ENTITY_AUDIT_GATE`. A
directory with no `manifest.json` (or an empty `gates` list) gets the two
default gates `G01` artifact continuity and `G14` promotion preflight. **These
`passed` flags are asserted by whoever wrote the manifest; canon does not
compute them.** Treat such an audit as proof that the artifact chain is intact
(the audit certifies the exact run hash that `promote` then checks), not as
evidence that the matches are correct. Correctness evidence comes from gold
labels, below.

**2. The frozen policy suite, which *is* computed.** It exists only when the
strategy declares `promotion: {new_ids: auto_accept, auto_accept: {...}}`.
`audit.suite` in that policy names a directory holding `policy_suite.json`,
and the audit re-runs the same strategy on that corpus and scores what the
policy would accept against your labels. Nothing in the file can claim a
precision; every input is pinned by `blake3:` hash and a mismatch refuses
(`suite_input_hash_mismatch`).

```text
SUITE/
  policy_suite.json   rows, rows_hash, profile, profile_hash, registry,
                      registry_snapshot_hash, gold, gold_hash,
                      gold_provenance, work_dir   (unknown keys are refused)
  gold.json           JSON array: [{"surface_id": "...", "entity_id": "..."}, ...]
```

- `gold.json` labels *surfaces with an entity*, not pairs: surfaces that share
  an `entity_id` are the same entity, different ids are distinct. It must cover
  exactly the prepared surface universe of the suite corpus (get the ids from
  `wd/prepare/surfaces.jsonl` after one run of the same rows and profile), have
  at least 3 labels and 2 entities, and at least one entity with more than one
  surface (so both positive and negative pairs exist).
- `gold_provenance` must be non-empty and states who labeled it. Operator
  labels are not replaceable by agent or model labels for a real-data claim.
- Hashes are `canon::witness::hash_bytes`, i.e. `blake3:` + hex of the file
  bytes (`b3sum` hex with that prefix). Any edit to rows, profile, registry
  snapshot or gold needs a new manifest.
- The policy passes only if the computed pair and component precision reach
  `min_pair_precision` / `min_component_precision`. A fixture-built suite
  (`tests/entity_profile_instrument.rs`,
  `declared_policy_runs_a_frozen_audit_then_promotes_exact_aliases`) proves the
  mechanics, not quality; label real samples before claiming a precision.

### Gold JSONL for `entity calibrate sweep`

`canon entity calibrate sweep RESULT --gold gold.jsonl --strategy strat.yaml`
reads one JSON object per line (a JSON array, or an object with a `gold`,
`labels`, `pairs` or `records` array, also works). Pair labels, not entity
labels:

```jsonl
{"left_surface_id": "s_aaa", "right_surface_id": "s_bbb", "label": "same_entity"}
{"left_surface_id": "s_aaa", "right_surface_id": "s_ccc", "label": "distinct_entity", "critical": true}
```

- Accepted labels: `same`/`same_entity`/`match`/`must_link`/`positive` and
  `distinct`/`distinct_entity`/`non_match`/`cannot_link`/`negative`.
  Anything else is refused.
- `critical: true` marks a false merge that must never happen; any accepted
  critical false merge fails the tuple.
- The sweep re-scores the run's own evidence pairs at candidate thresholds and
  recommends one only if a tuple meets `canon.entity.quality.v1`: precision
  at least 99.50% **and** recall at least 98.00% with zero critical false
  merges. Otherwise the status is `blocked` (`no threshold tuple satisfied
  canon.entity.quality.v1`) and no threshold is suggested.
- Deriving pair gold from entity gold: for every unordered pair of labeled
  surfaces, emit `same_entity` if their `entity_id` is equal, else
  `distinct_entity`. Label the sibling pairs that matter (RR vs RR H, Fund II
  vs Fund IV) explicitly as `distinct_entity`; they are the cases a score
  alone cannot separate.
- What a profile needs to pass: score-only support cannot separate suffix
  siblings from spelling variants, so a profile that reaches the gate needs
  anti-merge evidence for them: `protected_token_conflict` for numbered
  siblings, `attribute_conflict` / `anchor_conflict` where rows carry an
  attribute or registry-grade anchor. Check the operator catalog: only
  operators marked "yes" affect the sweep.

Quickest honest loop for a new profile: run once, copy surface ids from
`wd/prepare/surfaces.jsonl`, write `gold.json` (policy suite) or the pair
JSONL (sweep), run `calibrate sweep`, add anti-merge operators until it stops
reporting `blocked`, then pin the suite and run `entity audit`.

## Solver options (`solve:` in the strategy file)

Both settings are opt-in; without a `solve:` section the solver behaves exactly
as described above. They live in the file passed as `--strategy` (not in the
profile).

```yaml
strategy_id: my_strategy
strategy_version: 0.1.0
solve:
  hard_cannot_link: split_direct   # default: contradiction
  standalone_surfaces: include     # default: omit
```

**`hard_cannot_link: split_direct`.** Support edges whose two endpoints are
*directly* hard-cannot-linked are cut, and components are recomputed. "Sub III"
and "Sub IV" stop sharing a component; spelling variants of one vehicle
("Sub III LLC" / "Sub III, L.L.C.") stay merged because no hard cannot-link sits
between them. Every surface that lost an edge is kept as its own component, so
nothing disappears. A conflict that survives the cut (A~B and B~C supported,
A and C cannot-linked, no direct A~C support edge) stays a `contradiction` for a
human. The cut edges stay visible in `evidence/evidence.jsonl` (both the support
and the cannot-link hits), and `summary.counts.diagnostics_split_direct_cut_edges`
records how many were cut. Hyperedges from exact buckets are never cut.

**`standalone_surfaces: include`.** By default a surface with no support edge
and no incumbent ID is absent from the solve: it is not an entity and not a
review item. With `include` it becomes a one-surface component in state
`escrow`, reason `standalone_surface_no_support`, and is counted in
`summary.counts.diagnostics_standalone_surfaces`.

## Minting IDs for entities that matched nothing

`entity run` never mints an ID for a lone surface, and that is by design: the
only new-ID route is `promotion.new_ids: auto_accept`, which refuses any policy
that allows a one-surface component or zero positive support, and requires a
passing frozen audit. An ID for an entity with no matching evidence is an
operator-accepted fact, so it goes through the registry maintenance commands:

1. Run with `standalone_surfaces: include` (and `split_direct` if you have
   sibling vehicles) to list every surface that still needs an ID.
2. Review the list, then write one JSON object per line:
   `{"with_alias": ["aliases.json=Acme Fund II, LLC:MANUAL"], "canonical_type": "vehicle"}`
   (`with_alias` is the same `FILE=INPUT:RULE_ID` spec as `registry mint`;
   `canonical_type` is optional per line).
3. `canon registry mint-batch --registry REG --canonical-type vehicle --from batch.jsonl`

`mint-batch` allocates sequential IDs from the registry's `default_id_scheme`
(or `--prefix`), writes every alias, and bumps the version **once**. It is
atomic: any refusal (a duplicate input inside the batch or already in the
registry, a bad alias file, a lint error) leaves the registry byte-identical.
`--emit plain` prints one new ID per line.

For a later cut whose aliases belong to IDs already in the registry, use
`registry add-entries` instead of minting a second ID:

```jsonl
{"canonical_id":"ORG-000012","alias_file":"aliases.json","input":"Acme Holdings Ltd.","rule_id":"SESSION_TIER_B"}
```

```bash
canon registry add-entries --registry REG --from attach.jsonl --bump patch
```

The batch infers the incumbent canonical type, attaches all new aliases in one
versioned write, skips aliases already owned by that ID, and refuses unknown
IDs or cross-incumbent collisions without partial writes.

## Recording lookup misses for the next cut

Plain exact lookup can record what it did not find, so a driver can turn misses
into its next bounded batch. Canon records; it does not schedule or fetch.

```bash
canon rows.csv --registry REG --column name \
  --inbox-out misses.inbox.json --inbox-project P --inbox-run R1 \
  --inbox-seen-at 2026-11-16T00:00:00Z [--inbox-raw-ref]
```

Each unresolved value becomes one `canon.unresolved.inbox.v1` item (one item per
event key; a value missed again in a later run, with another `--inbox-run`,
gains an occurrence). The file is created or merged and replaced atomically;
stdout gains an `inbox{path,items_added,items_total,artifact_content_hash}`
block and nothing else changes (stderr in `--emit csv` mode). Canon reads no
clock, so `--inbox-seen-at` is required. The missed string is never stored:
`--inbox-raw-ref` adds an external reference to the input file, column and input
hash, and the driver reads the string from there. List what was recorded with
`canon inbox list --inbox misses.inbox.json`.

## Authoring a profile

Start from `canon entity profile init <built-in> --output p.yaml`. A profile
must declare non-empty `normalized_views`, `prepare`, `patch_namespaces`, and
all three evidence lanes (`support`, `cannot_link`, `relation_hints`); a
missing field is refused with `E_ENTITY_PROFILE` listing `missing` plus the
`supported_operators` per lane.

**Who owns what.** `entity run` takes its evidence lanes from the *profile*.
`--strategy` is read for its id, version, budgets and content hash; an
`evidence:` block in a separate strategy file has no effect. (The shipped
fixtures pass the profile file as the strategy, which is why that works there.)

For organization comparisons, `fold_initialisms` is an optional normalized-view
operator before `legal_basename`, for example `operators: [fold_initialisms,
legal_basename]`. It folds runs such as `J.S.` and `J S` to `JS` while leaving
ampersands, hyphens, and single class or series letters intact. The prepared
view keeps a marker such as the A in `Series A L.P.` separate from the dotted
legal form, so `legal_basename` can remove the suffix on its own. The prepared
view records `initialisms_folded` when it changes a name. Keep a separate raw
view for the filed spelling. A comparison on this view is candidate evidence;
promotion still follows the declared evidence and review rules.

### Try the included organization profile

Run `canon session derive --help` for the available profile names, and
`canon session derive --show-profile organization-name-review` for the
included version, operators and sample input. The JSON contains
`profile_yaml` and `observations_jsonl`. Use `--builtin-profile` to select an
included profile, or `--profile` to load a local YAML file.

From an empty scratch directory, compare two sessions before committing any
aliases. These commands use only the installed binary and shell tools.

```bash
cat > observations.jsonl <<'JSONL'
{"obs_id":"original","entity_type":"organisation","surface":"J S Cedar LLC","source":{"channel":"file","id":"sample-a","lineage":"sample-a"}}
{"obs_id":"variant","entity_type":"organisation","surface":"JS Cedar, LLC","source":{"channel":"file","id":"sample-b","lineage":"sample-b"}}
{"obs_id":"holdings","entity_type":"organisation","surface":"JS Cedar Holdings LLC","source":{"channel":"file","id":"sample-c","lineage":"sample-c"}}
JSONL
canon session rules init --out rules.yaml
canon session init --goal "Default comparison" --registry "default registry" --work-dir "default session" --registry-id default --prefix ORG --zero-pad 4
canon session init --goal "Organization review" --registry "review registry" --work-dir "review session" --registry-id review --prefix ORG --zero-pad 4
canon session ingest "default session" observations.jsonl
canon session ingest "review session" observations.jsonl
canon session derive "default session" --emit summary
canon session derive "review session" --builtin-profile organization-name-review --emit summary
canon session solve "review session" --rules rules.yaml --emit summary
canon session explain "review session" original --emit json
canon session frontier "review session" --seed-entity "J S Cedar LLC" --include-candidates --limit 10
```

The organization profile compares the initialism spellings in the first two
rows and records `name_similar`. The explain output gives the comparison
basis. The solve summary shows zero accepted identities. The Holdings row
remains separate. To establish identity, supply independent eligible evidence
through `session assert` and solve again. Commit is a separate command that
writes accepted decisions to the bound registry.

To take an item for investigation, run
`canon session frontier claim "review session" --include-candidates --worker reviewer --limit 1 --ttl-secs 300`.
Look at the candidate's observation IDs, comparison basis and source
references, then use `session explain` with either observation ID. A score
gives the strength of the name comparison. To settle the candidate, use
`session assert "review session" evidence.jsonl` with qualifying evidence
from independent sources and rerun `session solve`. Release the lease with
`session frontier release "review session" --claim-id <CLAIM_ID>`.

The discovery list appears when explicitly requested. It can be empty when
the session has no eligible unresolved comparisons. After upgrading an
older session, rerun solve to build its discovery list. Check
`discovery.omitted_pairs` for candidates outside the current review budget.

### Find alternate names from a shared role or composite attribute

Copy the [organization context review profile](../scripts/entity_sessions/organization_context_review.yaml)
into your working directory as `organization_context_review.yaml`. It adds
two optional retrieval tuples alongside the name comparisons. The role tuple
requires a contract, role and reporting period. The address tuple requires a
street and postal code. Choose the scope and period that make sense in your
data. For example, a register's `agreement_ref` and a filing's `contract_id`
can both map to `context.contract` when they use the same identifier namespace.

```bash
jq -nc '{name:"Quartz Works LLC",agreement_ref:"C-17",capacity:"signatory",as_of_quarter:"2025-Q1"} | {obs_id:"register-row",entity_type:"organisation",surface:.name,context:{contract:.agreement_ref,role:.capacity,period:.as_of_quarter},source:{channel:"file",id:"register",ancestry:{status:"known",origin_source_ids:["register"]}}}' > scoped.jsonl
jq -nc '{legal_name:"Glyph Inc",contract_id:"C-17",role:"signatory",reporting_period:"2025-Q1"} | {obs_id:"filing-row",entity_type:"organisation",surface:.legal_name,context:{contract:.contract_id,role:.role,period:.reporting_period},source:{channel:"file",id:"filing",ancestry:{status:"known",origin_source_ids:["filing"]}}}' >> scoped.jsonl
jq -nc '{obs_id:"missing-period",entity_type:"organisation",surface:"Fern Textile Co",context:{role:"signatory",contract:"C-17"},source:{channel:"file",id:"filing"}}' >> scoped.jsonl
canon session rules init --out rules.yaml
canon session init --goal "Scoped role review" --registry registry --work-dir review --registry-id review --prefix ORG --zero-pad 4
canon session ingest review scoped.jsonl
canon session derive review --builtin-profile organization-name-review
canon session solve review --rules rules.yaml --emit summary
canon session frontier review --include-candidates
canon session derive review --profile organization_context_review.yaml
canon session solve review --rules rules.yaml --emit summary
canon session frontier review --include-candidates
```

The first comparison yields no candidate for the register and filing rows.
The second shows the pair with `basis.tuple` and
`needs_independent_corroboration`. It reports the missing period under
`context_retrieval[].missing_or_placeholder_surfaces`. If a tuple exceeds
its `max_bucket_size`, derive reports it in
`large_posting_suppressed_count` and skips pairing that bucket. The existing
strategy limits still bound total candidate generation. Resolve the candidate
with separate eligible evidence and rerun solve before committing aliases.

If the sources can independently attest who occupied a role, declare
`same_slot` in `evidence.support` with `params.slot_fields:
"role,contract,period"` and `params.origin_policy: independent_ancestry`.
Keep copied reports tied to their original sources in `source.ancestry`.
An explicitly shared slot gives one evidence type under the declared solve
rules. Agreement on the same slot fields adds no second evidence type.
A contextual tuple used for retrieval gives zero.

### Prepare organization observations

For your own data, provide an observation ID, organization type, surface and
source record for each observation. Keep source ancestry when available and
include LEI only when supported by the source. If derive skips a row, inspect
the JSON `rejected_observations` section for the missing or invalid field.
The JSON derive output identifies the effective profile and its hash. An unknown
profile name is rejected by the CLI and help lists the available values.

Omit both profile selectors when deriving a fresh session to return to the
default. Use a fresh work directory with the intended registry because
changing profiles on an existing session leaves previously appended evidence
in that session.

### Candidate retrieval budgets

Candidate budgets belong to the strategy file under `block:`, not to the
profile's `blocking:` retrieval section:

```yaml
block:
  max_candidates_per_surface: 100
  max_candidates_per_operator: 25000
  max_candidates_per_run: 25000
  max_exact_bucket_size: 10000
```

The default per-operator and per-run limits scale from the per-surface limit
and the prepared surface count. An explicit value remains authoritative, but
the absolute safety ceiling still applies. If a run crosses a limit before
writing candidates, the refusal names the exact key (for example,
`block.max_candidates_per_run`), says that it belongs in the strategy file,
and includes a ready-to-paste `block:` fragment. A budget under `blocking:` or
in the profile file is reported as misplaced rather than ignored.

### Operator catalog

Every operator the profile validator accepts, and whether `canon entity run`
executes it. **"declared only" means the validator accepts it but `run` does
nothing with it** — `entity run --emit summary` prints a warning naming them.
Relation hints are never executed per operator: `run` emits one generic review
hint per retained candidate. `same_slot` is run by `session derive`, not
by `run`.

<!-- operator-catalog:start -->
| Lane | Operator | Executed by `entity run` |
|------|----------|--------------------------|
| support | exact_view | yes |
| support | anchor_match | yes |
| support | isin_cusip_arithmetic | yes |
| support | token_overlap | yes |
| support | string_similarity | yes |
| support | tfidf_cosine | yes |
| support | date_transposed_digits | yes |
| support | two_token_reversal | yes |
| support | numeric_within_tolerance | yes |
| support | date_exact | yes |
| support | categorical_match | yes |
| support | same_slot | declared only |
| cannot_link | anchor_conflict | yes |
| cannot_link | attribute_conflict | yes |
| cannot_link | protected_token_conflict | yes |
| relation_hints | related_brand_family | declared only |
| relation_hints | possible_successor_predecessor | declared only |
| relation_hints | same_parent_or_sponsor | declared only |
| relation_hints | division_of | declared only |
| relation_hints | parent_subsidiary_context | declared only |
| relation_hints | cross_profile_alignment | declared only |
| relation_hints | context_alignment | declared only |
| relation_hints | segment_alignment | declared only |
| relation_hints | issued_by | declared only |
| relation_hints | superseded_by | declared only |
<!-- operator-catalog:end -->

`tests/entity/run_review_handoff.rs` fails if this table and the code disagree.
Generic operators have a `view:` and `params:`; the Reg-AB-flavored ones
(`division_of` and `parent_subsidiary_context`) remain relation-hint
declarations; `entity run` emits one generic review hint for retained
candidates rather than executing each relation operator separately.

A support operator with no threshold (`string_similarity`/`tfidf_cosine`
without `min_score_units`) is disabled by design and produces no evidence.

### `protected_token_conflict`

Keeps numbered siblings apart ("Fund II" vs "Fund IV", "Sub III" vs "Sub IV").
Required: `view`. Optional params:

- `protect` — comma list of `digits`, `roman`, `none`. Default `digits,roman`.
  `digits` protects any token containing a digit. `roman` protects series
  numerals written with only i/v/x, two letters or longer, up to xxxix.
  Single letters and other Roman letters are not protected (initials and words
  like "mix" are common); list them in `protected_tokens` if you need them.
- `protected_tokens` — extra comma-separated tokens to protect.
- `shared_context_view` — optional declared normalized view. Exact, non-empty
  equality on both surfaces can scope a protected-token conflict even when
  their unprotected whitespace tokens are disjoint. Missing, blank or different
  values supply no such scope; an unknown view refuses. This is conflict
  evidence only, never identity support or acceptance authority.
- `score_units` — `0` disables the operator.

By default, a pair is cut (hard cannot-link) only when its protected-token sets differ
**and** the two names still share an unprotected token. "Acme Coffee" vs
"Acme Coffee Shop" is not cut; unrelated names are not made distinct by a
stray digit.

With `shared_context_view`, a differing protected-token set can also cut the
pair within that explicitly shared context. Tokenization is unchanged: for
example, `Example 2 Company` and `Example2Company` have different whole protected
tokens and are conservatively cut when they share that context, despite the
same numeral. This option does not establish numbered-name recall or split
condensed identifiers into inferred words.

## Enrichment: where agent-sourced facts live

Decision (bd-6znd): enrichment stays **upstream** of the workbench. The
workbench has no "agent sources facts" step and no enrichment-row contract.

- Add the facts as extra columns on the rows, with sibling provenance columns
  (`<fact>_source`, `<fact>_retrieved_at`, `<fact>_receipt`).
- List the provenance columns in the profile's `prepare.provenance_fields` so
  they ride along on the prepared surface for review.
- Map an agent-sourced fact to `context_fields` (support, never a hard cut) by
  default. Map it to `anchor_fields` only when its source is registry-grade;
  an anchor conflict is a hard cannot-link.

Revisit only if a second use case needs a shared enrichment shape.

## Alternates and member lists (`name_structure`)

A profile view with the `name_structure` operator makes `session derive` parse
each surface (`namekit::structure`). Only what the source string states becomes
evidence:

- `X (dba Y)`, `X, f/k/a Y`, `X aka Y` (markers: dba, d/b/a, doing business as,
  trading as, fka, f/k/a, formerly known as, aka, a/k/a; `formerly` and `t/a`
  only in parentheses or after a comma): `asserted_alias` to an observation
  whose whole surface equals X after the listed steps. A match to Y is also
  `asserted_alias` for rename and alias markers. For trade names, a match to
  Y supplies `name_equivalent` evidence that needs corroboration to join
  entities. Solve applies this rule to previously derived trade-name
  assertions too. An imported `distinct` adjudication for the pair excludes
  the derived trade-name support from solve and retains the source evidence.
  The observation itself is the citation, and the basis holds the marker,
  primary and alternate.
- Lists (`;`, ` / `, newline, or ` and ` / ` & ` only when every side ends in a
  legal form): the surface is `multi_party`. `related` (co_borrower_of) to the
  observations equal to a member, never `name_equivalent`; two lists are
  equivalent only when their member sets are equal. A session-stated `related`
  pair that something else would merge is a `related_not_same` contradiction.
- "Johnson and Johnson", "Smith, Jones and Partners LLP" and bare commas are
  never split (step `no_split:ambiguous_conjunction`). No alias without a marker,
  none from similarity.

The derive output has a `structure` block (counts, alternate surfaces, lists).

## Units inside a firm (`part_of`, role-scoped spellings)

A group inside a firm is its own entity, `part_of` the firm; it is never an alias
and never merged into it. A unit exists only on evidence: a listed phrase on one
surface (`X, a division of Y`, `a unit of`, `a business unit of`, `an operating
division of`, with the `name_structure` operator), an asserted `related` /
`part_of` with a human asserter or a document citation, or a different
authoritative key on the two sides. Role, similarity and shared tokens never
make a unit.

- Opt the registry in once: `canon registry scope-policy --registry REG
  --optional-dimension role --bump patch`.
- A spelling that means the unit only in a role is an `asserted_alias` whose
  basis carries `scope: {role: R}` and `subject: <obs id of the scoped
  spelling>`. It never merges; commit writes it scoped `role=R` on the unit's id
  and refuses with `scope_policy_missing` when the registry did not opt in.
- Lookup: `--scope role=R` returns the unit when an entry is scoped exactly so,
  otherwise the unscoped entry; a bare lookup returns the unscoped entry.
  Mappings from a registry with the policy report `matched_scope`.
- Solve: an observation with `context.role = R` tries the role-scoped entry
  first. `units` lists each `part_of` unit with its evidence; `scoped_aliases`
  lists the role-scoped spellings.

## Places: grains, place evidence and hierarchy

A place is resolved by the same loop as a name; nothing here is a second solver.
Canon does not parse addresses, geocode, or read geometry: an adapter or agent
runs the spatial join (Snowflake `ST_CONTAINS` / `ST_DWITHIN`, Overture, county
parcels) and asserts the result with the basis that makes it inspectable.

**Grains.** `site`, `parcel`, `building`, `unit` and `address` are entity kinds:
give each its own entry in the `--registries` map, so each mints from its own id
space and exact lookup against a grain's registry works like any name lookup. Two
grains never share a node or a cluster, even when they share a surface string
("1633 Broadway" as a building and as an address is two clusters, two ids).
Authoritative keys (`apn`, a building id, a unit id) are ordinary `keys:` rules:
a shared value is tier A, two different values in one cluster is `key_conflict`.
Key values are opaque trimmed strings; normalising an APN is the adapter's job.

**Support, same grain only.** Rules decide the tier; the type grants nothing.

| Type | Basis field required | Where the rules usually place it |
|------|----------------------|----------------------------------|
| `same_parcel_id`, `same_apn` | `parcel_id` / `apn`; a locator and content hash for a non-human asserter | `tier_a.evidence_types` |
| `address_canonical_match` | `canonical_address` | `tier_b.eligible_evidence_types` |
| `point_in_parcel`, `footprint_overlap` | `method` (`overlap_ratio` in (0,1] when given) | tier B |
| `deed_chain_link` | `instrument` | tier B |
| `assessor_corroboration` | `field` | tier B |

**Vetoes.** Each is a hard cannot-link like `distinct`; the basis must prove the
claim or the row is rejected at assert (`invalid_basis`).

- `conflicting_authoritative_apn`: `basis.left_value` and `basis.right_value`,
  two different identifiers.
- `disjoint_parcels`: `basis.distance_m` beyond a declared `basis.threshold_m`.
- `grain_mismatch`: `basis.left_grain` and `basis.right_grain`, two different
  place grains.

A veto matters when something would merge the pair: the cluster is a
`contradiction` with reason `distinct` and the veto kinds in `conflict_reasons`,
nothing in it is committed, and commit writes the pair to
`_escrow/cannot_link.jsonl` with the veto kind as the reason. When both sides
already resolve to the same incumbent, the contradiction stays in the solve.
Use a reviewed registry correction to separate the spellings before recording
an exclusion. A registry ID used only as an anchor supplies no new alias.

**Hierarchy, never identity.** `part_of`, `located_on` and `contains_unit`
(`related` evidence with `basis.relation` and `basis.subject`) are the only
evidence that crosses grains, and only along these (subject, object) pairs:
`part_of` unit-building, unit-site, building-site, parcel-site; `located_on`
building-parcel, unit-parcel, address-parcel, address-building; `contains_unit`
building-unit, site-unit. A unit is never collapsed into a building, nor a
building into a parcel. Any other evidence between two place grains (a
`point_in_parcel` between an address and a parcel, `part_of` in the wrong
direction, `parent_of` across grains) is not applied: solve reports a
`grain_mismatch` contradiction naming the evidence, commit writes nothing for it
and opens no review. Evidence between a place grain and a non-place kind is still
the `cross_entity_type_evidence` refusal. A `grain_mismatch` veto between two
different grains agrees with the grains and has nothing to veto.

**Commit.** A relation between two different grains is written once, by the
registry of whichever of the two kinds commits later (the map's kind-name order),
so the earlier kind's newly minted id is known. Registry export cards and the
search index read one registry's `relations.jsonl`. They show a cross-grain
relation on whichever endpoint that registry holds and name the other endpoint
by its committed id. The other endpoint's own registry export does not show it.

## Parties: grains, relations and fund series

People and firms follow the same pattern as places. Nothing here is a second
solver.

**Grains.** `person`, `org`, `trust`, `fund` and `spe` are party kinds. Give
each its own entry in the `--registries` map. Two party grains never share a
node, a cluster or an id: "John A. Smith" the person and "John A. Smith" the
trust are two clusters, even with the same key. The grain names are exact: an
`entity_type` of `organisation` or `company` is an ordinary kind, not a party
grain.

**Relations, never identity.** `related` evidence with one of these relations
is the only evidence that crosses two party grains, and only from the listed
subject to the listed object (`basis.subject` is the subject):

| Relation | Subject -> object |
|----------|-------------------|
| `trust_of` | trust -> person, org |
| `sponsors` | org, person -> spe, fund; fund -> spe |
| `guarantees` | person -> spe, org, fund, trust; org -> spe, fund; fund -> spe |
| `manages` | org, person -> fund, spe, trust |
| `controls` | person -> org, spe, fund, trust; org -> spe, fund, trust; trust -> org, spe; fund -> spe, org |
| `subsidiary_of` | spe -> org, fund, trust; fund -> org |

Any other evidence between two party grains (a `name_equivalent` or `same_key`
between a person and a trust, `manages` from a fund to an org) is not applied:
solve reports a `grain_mismatch` contradiction naming the evidence, and commit
writes nothing for it. Evidence between a party grain and any other kind is
still the `cross_entity_type_evidence` refusal. The same relations are accepted
between two observations of one type.

Commit writes `trust_of` under the engine's relation vocabulary and the other
five under `canon.entity.session.party_relations`. `subsidiary_of` may not form
a cycle. A rules file cannot declare a role that reuses one of these names.

**Fund series.** Declare a normalized view with the `fund_series` operator (the
default derive profile has one) and derive reads a trailing series number off
each name, after any legal form: a Roman numeral from I to CCCXCIX in its
standard spelling, or one to four digits. "Apex Capital Fund II, LP" is stem
`apex capital fund`, series 2. Two names of one declared type with the same
stem and different series get a `distinct` record with `basis.rule`
`distinct_fund_series` and `basis.authority` `authoritative_incompatibility`,
so they never merge, whatever slot or name evidence agrees. "Fund III" and
"Fund 3" are the same series and get nothing. A name with no series token
claims nothing against one that has one. Observations declared `person` or
`trust` are skipped. The output reports `fund_series.names_with_series` and
`fund_series.distinct_records`. A stem shared by more than 200 names of one
type ("Loan 1" to "Loan 9000") is a row label, not a fund family: it is not
compared, and is listed in `fund_series.stems_not_compared` as `<type>:<stem>`.

The stem is compared exactly after case and punctuation are dropped, so "Apex
Capital Fund II" and "Apex Capital Partners Fund III" are not compared. The
reading is positional: a name that ends in a number for another reason ("Pier
39") is treated as a series, and only matters if another name of the same type
has the same stem and a different number.
