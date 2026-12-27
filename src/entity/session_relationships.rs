//! Observation-level, opt-in relationship inspection and bounded postings.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Refusal,
    entity::{
        evidence_ir::{
            CANON_EVIDENCE_VERSION, EvidenceExtension, EvidenceExtensionValue, EvidenceKind,
            EvidenceOperatorRef, EvidencePolicyRef, EvidenceProvenanceRef, EvidenceRecord,
            EvidenceTarget, canonicalize_record,
        },
        publication::EntityPublicationSnapshot,
        score::ScoreUnits,
        session::{
            ROLE_RELATIONS, SessionSolveArtifact, SessionSolveRegistry,
            aggregate_registry_metadata, registry_escrow_snapshot_hash, registry_snapshot_hash,
            relation_subject_node, relation_value,
        },
        session_explain::{explain_refusal, extension_value},
        session_provenance::effective_sensitivity,
    },
    identity_scope::{
        CoreScopeDimension, IdentityScope, ScopeBinding, ScopeDimensionBinding, ScopeDimensionRef,
        finalize_scope,
    },
    keys::is_placeholder,
    portable::snapshot::SnapshotEntry,
    registry,
    session::SessionManifest,
    temporal::relation::{
        DirectedRelationFact, IntervalBoundary, RelationEntityTypeRef, RelationKindRef,
        TimeInterval,
    },
    witness::hash_bytes,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    max_posting_size: usize,
    max_paths: usize,
    #[serde(default)]
    subjects: BTreeMap<String, Binding>,
    rules: Vec<Rule>,
    discovery: Option<DiscoverySettings>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct DiscoverySettings {
    bridge: Option<Bridge>,
    #[serde(default)]
    expand_accepted_neighbors: bool,
    max_pair_checks: usize,
    max_candidates: usize,
    review_slots: usize,
    min_shared_neighbors: usize,
    overlap: Overlap,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bridge {
    relation: String,
    direction: Direction,
    role: Option<String>,
    closures: std::path::PathBuf,
}

impl Bridge {
    /// A registry stores a reference to the closure. Check the exported
    /// manifest against that reference and the two raw endpoints before use.
    fn verifies(&self, fact: &DirectedRelationFact, registry_id: &str, relation: &str) -> bool {
        let Some(hash) = fact.provenance.closure_hash.as_deref() else {
            return false;
        };
        let Some(hex) = hash.strip_prefix("blake3:") else {
            return false;
        };
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let Ok(bytes) = fs::read(self.closures.join(hex).join("closure.json")) else {
            return false;
        };
        if hash_bytes(&bytes) != hash {
            return false;
        }
        let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else {
            return false;
        };
        let decision = &manifest["decision"];
        let Some(outcome) = fact.provenance.outcome_ref.as_deref() else {
            return false;
        };
        let Some(fragment) = fact.provenance.fragment.as_deref() else {
            return false;
        };
        manifest["version"] == super::session_provenance::SESSION_CLOSURE_VERSION
            && manifest["kind"] == "relation"
            && manifest["outcome_ref"] == outcome
            && manifest["inputs"]["registry"]["id"] == registry_id
            && manifest["upstream"].as_array().is_some_and(Vec::is_empty)
            && decision["relation"] == relation
            && decision["subject_id"] == fact.subject.identity_id
            && decision["object_id"] == fact.object.identity_id
            && (decision["valid_from"].is_null()
                || decision["valid_from"] == json!(fact.valid_time.start_at))
            && manifest["evidence_ids"] == json!(fragment.split(',').collect::<Vec<_>>())
            && manifest["observations"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty() && !rows.iter().any(restricted))
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Overlap {
    WeightedJaccard,
    Jaccard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipDiscovery {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub neighbor_bindings: BTreeMap<String, GroundedBinding>,
    pub profile_hash: String,
    #[serde(default)]
    pub registry_definition_hashes: BTreeMap<String, String>,
    pub review_slots: usize,
    pub pair_checks: usize,
    pub work_limit_reached: bool,
    pub suppressed_postings: usize,
    pub eligible_pairs: usize,
    pub emitted_pairs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroundedBinding {
    pub cluster: String,
    pub evidence_ids: Vec<String>,
    pub observation_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    subject_kind: String,
    relation: String,
    direction: Direction,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    when: BTreeMap<String, String>,
    neighbor: Endpoint,
    #[serde(default)]
    time: Option<TimeFields>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    kind: String,
    observation_id: Option<String>,
    display: Option<String>,
    binding: Option<Binding>,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Binding {
    CanonicalId {
        field: String,
    },
    ScopedKey {
        field: String,
        rule_id: String,
        scope: BTreeMap<CoreScopeDimension, String>,
    },
}

impl Binding {
    fn witness_key(&self, row: &Value) -> Value {
        match self {
            Self::CanonicalId { field: name } => json!(["canonical_id", field(row, name)]),
            Self::ScopedKey {
                field: name,
                rule_id,
                scope,
            } => {
                let values = scope
                    .iter()
                    .map(|(dimension, path)| (dimension, field(row, path)))
                    .collect::<BTreeMap<_, _>>();
                json!(["scoped_key", rule_id, field(row, name), values])
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum TimeFields {
    Instant { field: String },
    Interval { start: String, end: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Direction {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub(crate) struct CanonicalEndpoint {
    pub(crate) kind: String,
    pub(crate) registry_id: String,
    pub(crate) registry_version: String,
    pub(crate) snapshot_hash: String,
    pub(crate) canonical_id: String,
}

#[derive(Debug, Clone, Serialize)]
struct BoundEndpoint {
    #[serde(skip_serializing_if = "Option::is_none")]
    proof: Option<GroundedBinding>,
    kind: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    canonical: Option<CanonicalEndpoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    observation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<IdentityScope>,
}

impl BoundEndpoint {
    fn unseen(kind: &str, status: &'static str) -> Self {
        Self {
            proof: None,
            kind: kind.into(),
            status,
            canonical: None,
            observation_id: None,
            display: None,
            key: None,
            scope: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Validity {
    Unknown,
    Instant { at: String },
    Interval { interval: TimeInterval },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RelationshipWitness {
    witness_id: String,
    pub(crate) observation_id: Option<String>,
    subject_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subject: Option<CanonicalEndpoint>,
    pub(crate) relation: String,
    pub(crate) direction: Direction,
    pub(crate) role: Option<String>,
    neighbor: BoundEndpoint,
    pub(crate) validity: Validity,
    provenance: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PostingKey {
    pub(crate) subject_kind: String,
    pub(crate) relation: String,
    pub(crate) direction: Direction,
    pub(crate) role: Option<String>,
    pub(crate) neighbor: CanonicalEndpoint,
}

impl RelationshipWitness {
    fn posting_key(&self) -> Option<PostingKey> {
        Some(PostingKey {
            subject_kind: self.subject_kind.clone(),
            relation: self.relation.clone(),
            direction: self.direction,
            role: self.role.clone(),
            neighbor: self.neighbor.canonical.as_ref()?.clone(),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RelationshipNeighborhood {
    observations_generation: String,
    evidence_generation: Option<String>,
    paths: Vec<RelationshipWitness>,
    oversized_postings: usize,
    largest_omitted_posting: usize,
    paths_omitted_by_degree: usize,
    paths_omitted_by_limit: usize,
    restricted_observations: usize,
}

impl RelationshipNeighborhood {
    pub(crate) fn render_summary(&self) -> String {
        format!(
            "relationship_paths={} oversized_postings={} degree_omissions={} limit_omissions={} restricted_observations={}",
            self.paths.len(),
            self.oversized_postings,
            self.paths_omitted_by_degree,
            self.paths_omitted_by_limit,
            self.restricted_observations,
        )
    }
}

/// Shared by inspection and later candidate retrieval. Oversized postings
/// retain a count and never expand to candidate pairs.
pub(crate) struct RelationshipIndex {
    neighbor_bindings: BTreeMap<String, GroundedBinding>,
    pub(crate) paths: Vec<RelationshipWitness>,
    by_observation: BTreeMap<String, Vec<usize>>,
    by_subject: BTreeMap<CanonicalEndpoint, Vec<usize>>,
    pub(crate) postings: BTreeMap<PostingKey, Posting>,
    witness_ids: BTreeSet<String>,
    verified_bridges: BTreeSet<String>,
    bridge_checks: usize,
    max_posting_size: usize,
    max_paths: usize,
    subjects_by_observation: BTreeMap<String, CanonicalEndpoint>,
    restricted_observations: BTreeSet<String>,
    contradicted_observations: BTreeSet<String>,
    observations_generation: String,
    evidence_generation: Option<String>,
    discovery: Option<DiscoverySettings>,
    profile_hash: String,
    registry_definition_hashes: BTreeMap<String, String>,
}

pub(crate) enum Posting {
    Retained(Vec<usize>),
    Suppressed { count: usize },
}

struct DatedPath<'a> {
    node: &'a str,
    witness: &'a RelationshipWitness,
    validity: DatedSpan,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct DatedSpan {
    start: Option<String>,
    end: Option<String>,
    start_inclusive: bool,
    end_inclusive: bool,
    precision: usize,
}

impl DatedSpan {
    pub(super) fn from_validity(validity: &Validity) -> Option<Self> {
        let (start, end, start_inclusive, end_inclusive) = match validity {
            Validity::Unknown => return None,
            Validity::Instant { at } => (Some(at.as_str()), Some(at.as_str()), true, true),
            Validity::Interval { interval } => (
                interval.start_at.as_deref(),
                interval.end_at.as_deref(),
                interval.start_bound == IntervalBoundary::Inclusive,
                interval.end_bound == IntervalBoundary::Inclusive,
            ),
        };
        let start = match start {
            Some(value) => Some(time_value(value)?),
            None => None,
        };
        let end = match end {
            Some(value) => Some(time_value(value)?),
            None => None,
        };
        let precision = start.as_ref().or(end.as_ref())?.len();
        if let (Some(start), Some(end)) = (&start, &end)
            && (start.len() != end.len()
                || start > end
                || (start == end && !(start_inclusive && end_inclusive)))
        {
            return None;
        }
        Some(Self {
            start,
            end,
            start_inclusive,
            end_inclusive,
            precision,
        })
    }

    fn intersection(&self, other: &Self) -> Option<Validity> {
        if !self.overlaps(other) {
            return None;
        }
        let start = self.start.clone().max(other.start.clone());
        let end = match (&self.end, &other.end) {
            (Some(a), Some(b)) => Some(a.min(b).clone()),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        let start_inclusive = [self, other]
            .iter()
            .all(|span| span.start != start || span.start_inclusive);
        let end_inclusive = [self, other]
            .iter()
            .all(|span| span.end != end || span.end_inclusive);
        Some(Validity::Interval {
            interval: TimeInterval {
                start_at: start,
                end_at: end,
                start_bound: if start_inclusive {
                    IntervalBoundary::Inclusive
                } else {
                    IntervalBoundary::Exclusive
                },
                end_bound: if end_inclusive {
                    IntervalBoundary::Inclusive
                } else {
                    IntervalBoundary::Exclusive
                },
            },
        })
    }

    pub(super) fn overlaps(&self, other: &Self) -> bool {
        let precedes = |left: &Self, right: &Self| {
            left.end
                .as_ref()
                .zip(right.start.as_ref())
                .is_some_and(|(end, start)| {
                    end < start || (end == start && !(left.end_inclusive && right.start_inclusive))
                })
        };
        self.precision == other.precision && !precedes(self, other) && !precedes(other, self)
    }
}

struct SharedNeighbor<'a> {
    weight: u64,
    key: &'a PostingKey,
    left: &'a RelationshipWitness,
    right: &'a RelationshipWitness,
}

impl RelationshipIndex {
    pub(crate) fn discover<'a>(
        &'a self,
        subject_node: impl Fn(&str) -> Option<&'a str>,
        eligible: impl Fn(&str, &str) -> bool,
    ) -> Result<(Vec<EvidenceRecord>, RelationshipDiscovery), Refusal> {
        let settings = self.discovery.as_ref().ok_or_else(|| {
            refusal("Supply a relationship profile with a discovery section to solve")
        })?;
        let mut postings = Vec::new();
        let mut suppressed_postings = 0;
        let mut neighborhoods = BTreeMap::<&str, BTreeMap<&CanonicalEndpoint, u64>>::new();
        for (key, posting) in &self.postings {
            let Posting::Retained(indices) = posting else {
                suppressed_postings += 1;
                continue;
            };
            let mut paths = indices
                .iter()
                .filter_map(|&index| {
                    let witness = &self.paths[index];
                    let node = subject_node(witness.observation_id.as_deref()?)?;
                    let validity = DatedSpan::from_validity(&witness.validity)?;
                    Some(DatedPath {
                        node,
                        witness,
                        validity,
                    })
                })
                .collect::<Vec<_>>();
            paths.sort_unstable_by(|a, b| {
                (a.node, &a.validity, &a.witness.witness_id).cmp(&(
                    b.node,
                    &b.validity,
                    &b.witness.witness_id,
                ))
            });
            paths.dedup_by(|a, b| a.node == b.node && a.validity == b.validity);
            let subjects = paths.iter().map(|path| path.node).collect::<BTreeSet<_>>();
            let degree = subjects.len();
            if degree == 0 {
                continue;
            }
            let weight = match settings.overlap {
                Overlap::WeightedJaccard => 10_000_u64.div_ceil(degree as u64),
                Overlap::Jaccard => 1,
            };
            for subject in subjects {
                let entry = neighborhoods
                    .entry(subject)
                    .or_default()
                    .entry(&key.neighbor)
                    .or_default();
                *entry = (*entry).max(weight);
            }
            if degree > 1 {
                postings.push((degree, key, weight, paths));
            }
        }
        // Spend a bounded comparison budget on the rarest usable postings first.
        postings.sort_unstable_by_key(|(degree, key, _, _)| (*degree, *key));
        let mut shared =
            BTreeMap::<(&str, &str), BTreeMap<&CanonicalEndpoint, SharedNeighbor<'_>>>::new();
        let mut pair_checks = self.bridge_checks;
        let mut work_limit_reached = false;
        'postings: for (_, key, weight, paths) in postings {
            for left in &paths {
                let first_other_node = paths.partition_point(|path| path.node <= left.node);
                for right in &paths[first_other_node..] {
                    if pair_checks == settings.max_pair_checks {
                        work_limit_reached = true;
                        break 'postings;
                    }
                    pair_checks += 1;
                    if left.validity.overlaps(&right.validity) {
                        let neighbors = shared.entry((left.node, right.node)).or_default();
                        let candidate = SharedNeighbor {
                            weight,
                            key,
                            left: left.witness,
                            right: right.witness,
                        };
                        let best = neighbors
                            .entry(&key.neighbor)
                            .or_insert_with(|| SharedNeighbor { ..candidate });
                        if candidate.weight > best.weight {
                            *best = candidate;
                        }
                    }
                }
            }
        }
        let totals = neighborhoods
            .into_iter()
            .map(|(node, neighbors)| (node, neighbors.values().sum::<u64>()))
            .collect::<BTreeMap<_, _>>();
        let mut ranked = Vec::new();
        for ((left, right), neighbors) in shared {
            if neighbors.len() < settings.min_shared_neighbors || !eligible(left, right) {
                continue;
            }
            let intersection = neighbors.values().map(|entry| entry.weight).sum::<u64>();
            let union = totals[left] + totals[right] - intersection;
            let score = ScoreUnits::from_ratio_parts(intersection, union)
                .expect("nonempty shared neighbors");
            ranked.push((score, left, right, neighbors));
        }
        ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| (a.1, a.2).cmp(&(b.1, b.2))));
        let eligible_pairs = ranked.len();
        let records = ranked
            .into_iter()
            .take(settings.max_candidates)
            .map(|(score, _, _, neighbors)| {
                self.discovery_record(score, settings.overlap, neighbors)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let statistics = RelationshipDiscovery {
            neighbor_bindings: self.neighbor_bindings.clone(),
            profile_hash: self.profile_hash.clone(),
            registry_definition_hashes: self.registry_definition_hashes.clone(),
            review_slots: settings.review_slots,
            pair_checks,
            work_limit_reached,
            suppressed_postings,
            eligible_pairs,
            emitted_pairs: records.len(),
        };
        Ok((records, statistics))
    }

    fn discovery_record(
        &self,
        score: ScoreUnits,
        overlap: Overlap,
        neighbors: BTreeMap<&CanonicalEndpoint, SharedNeighbor<'_>>,
    ) -> Result<EvidenceRecord, Refusal> {
        // The full paths can be read by witness and observation ID in explain.
        // Keep the inline excerpt small enough to fit the evidence IR contract.
        let path_count = neighbors.len();
        let witnesses = neighbors
            .values()
            .map(|entry| (&entry.left.witness_id, &entry.right.witness_id))
            .collect::<Vec<_>>();
        let witness_bytes = serde_json::to_vec(&witnesses).expect("witness IDs serialize");
        let [left_id, right_id] = neighbors
            .values()
            .map(|entry| {
                [
                    entry.left.observation_id.as_deref().unwrap(),
                    entry.right.observation_id.as_deref().unwrap(),
                ]
            })
            .min()
            .expect("nonempty shared neighbors");
        let paths = neighbors
            .into_iter()
            .take(3)
            .map(|(neighbor, entry)| {
                let mut path = json!({
                    "neighbor": neighbor,
                    "relation": entry.key.relation,
                    "direction": entry.key.direction,
                    "weight": entry.weight,
                    "observation_ids": [entry.left.observation_id, entry.right.observation_id],
                    "witness_ids": [entry.left.witness_id, entry.right.witness_id],
                    "validity": [entry.left.validity, entry.right.validity],
                });
                if let Some(role) = &entry.key.role {
                    path["role"] = json!(role);
                }
                if let Some(proof) = &entry.left.neighbor.proof {
                    path["binding_proof"] = json!(proof);
                }
                for (side, witness) in [("left_bridge", entry.left), ("right_bridge", entry.right)]
                {
                    if let Some(bridge) = witness.provenance.get("bridge") {
                        path[side] = bridge.clone();
                    }
                }
                path
            })
            .collect::<Vec<_>>();
        let basis = json!({
            "method": "relationship_overlap",
            "overlap": overlap,
            "score_units": score,
            "shared_neighbors": path_count,
            "omitted_paths": path_count - paths.len(),
            "paths": paths,
        });
        canonicalize_record(EvidenceRecord {
            version: CANON_EVIDENCE_VERSION.into(),
            kind: EvidenceKind::ContextOnly,
            target: EvidenceTarget::Pair {
                left_id: left_id.to_string(),
                right_id: right_id.to_string(),
            },
            operator: EvidenceOperatorRef {
                namespace: "session".into(),
                operator_id: "relationship_candidate".into(),
                operator_version: "v1".into(),
                adapter_id: None,
            },
            reason_code: "relationship_overlap".into(),
            policy: EvidencePolicyRef {
                policy_id: "canon.entity.session.relationship-discovery".into(),
                policy_version: "v1".into(),
                content_hash: self.profile_hash.clone(),
            },
            provenance: vec![EvidenceProvenanceRef {
                source_type: "session_relationships".into(),
                source_id: self.observations_generation.clone(),
                locator: "solve/solve.json#derived_evidence".into(),
                content_hash: hash_bytes(&witness_bytes),
                observed_at: None,
            }],
            extensions: vec![EvidenceExtension {
                namespace: "session".into(),
                schema_ref: "canon.entity.session.relationship_candidate.v1".into(),
                payload: BTreeMap::from([(
                    "basis".into(),
                    serde_json::from_value::<EvidenceExtensionValue>(basis).map_err(|error| {
                        refusal(format!("Invalid relationship candidate path: {error}"))
                    })?,
                )]),
            }],
            ..EvidenceRecord::default()
        })
        .map_err(|error| refusal(format!("Invalid relationship candidate: {error}")))
    }
}

impl RelationshipIndex {
    fn new(profile: &Profile, solve: &SessionSolveArtifact) -> Self {
        Self {
            neighbor_bindings: BTreeMap::new(),
            paths: Vec::new(),
            by_observation: BTreeMap::new(),
            by_subject: BTreeMap::new(),
            postings: BTreeMap::new(),
            witness_ids: BTreeSet::new(),
            verified_bridges: BTreeSet::new(),
            bridge_checks: 0,
            max_posting_size: profile.max_posting_size,
            max_paths: profile.max_paths,
            subjects_by_observation: BTreeMap::new(),
            restricted_observations: BTreeSet::new(),
            contradicted_observations: solve
                .contradictions
                .iter()
                .flat_map(|fact| fact.obs_ids.iter().cloned())
                .collect(),
            observations_generation: solve.inputs.observations_generation.clone(),
            evidence_generation: solve.inputs.evidence_generation.clone(),
            discovery: profile.discovery.clone(),
            profile_hash: String::new(),
            registry_definition_hashes: BTreeMap::new(),
        }
    }

    /// Expand only original, grounded observations. Never walk a derived
    /// witness again or use a session-local candidate as a committed edge.
    fn expand_bridge(&mut self, bridge: &Bridge) -> Result<(), Refusal> {
        let mut expanded = Vec::new();
        let budget = self
            .discovery
            .as_ref()
            .expect("discovery enabled")
            .max_pair_checks;
        let mut checks = 0;
        for path in &self.paths {
            if path.observation_id.is_none() || path.neighbor.status != "bound" {
                continue;
            }
            let Some(neighbor) = &path.neighbor.canonical else {
                continue;
            };
            let Some(dates) = DatedSpan::from_validity(&path.validity) else {
                continue;
            };
            let Some(edges) = self.by_subject.get(neighbor) else {
                continue;
            };
            for &i in edges {
                let edge = &self.paths[i];
                if edge.observation_id.is_some()
                    || edge.direction != bridge.direction
                    || edge.relation != bridge.relation
                    || edge.role != bridge.role
                    || !self.verified_bridges.contains(&edge.witness_id)
                {
                    continue;
                }
                let Some(target) = &edge.neighbor.canonical else {
                    continue;
                };
                if target == neighbor || path.subject.as_ref() == Some(target) {
                    continue;
                }
                checks += 1;
                if checks > budget {
                    return Err(refusal("Relationship bridge exceeds max_pair_checks"));
                }
                let Some(validity) = DatedSpan::from_validity(&edge.validity)
                    .and_then(|span| dates.intersection(&span))
                else {
                    continue;
                };
                let mut derived = path.clone();
                derived.witness_id = hash_bytes(
                    &serde_json::to_vec(&(&path.witness_id, &edge.witness_id))
                        .expect("witness IDs serialize"),
                );
                derived.neighbor = edge.neighbor.clone();
                derived.validity = validity;
                derived.provenance["bridge"] = json!({"from":neighbor,"via":edge.witness_id,
                    "relation":edge.relation,"direction":edge.direction,
                    "relation_id":edge.provenance["relation_id"],"closure_hash":edge.provenance["source"]["closure_hash"],
                    "outcome_ref":edge.provenance["source"]["outcome_ref"]});
                if let Some(role) = &edge.role {
                    derived.provenance["bridge"]["role"] = json!(role);
                }
                expanded.push(derived);
            }
        }
        self.bridge_checks = checks;
        for path in expanded {
            self.insert(path);
        }
        Ok(())
    }

    fn insert(&mut self, path: RelationshipWitness) {
        if !self.witness_ids.insert(path.witness_id.clone()) {
            return;
        }
        let index = self.paths.len();
        if let Some(id) = &path.observation_id {
            self.by_observation
                .entry(id.clone())
                .or_default()
                .push(index);
        }
        if let Some(subject) = &path.subject {
            self.by_subject
                .entry(subject.clone())
                .or_default()
                .push(index);
        }
        if !path
            .observation_id
            .as_ref()
            .is_some_and(|id| self.contradicted_observations.contains(id))
            && let Some(key) = path.posting_key()
        {
            let posting = self
                .postings
                .entry(key)
                .or_insert_with(|| Posting::Retained(Vec::new()));
            match posting {
                Posting::Retained(indices) if indices.len() == self.max_posting_size => {
                    *posting = Posting::Suppressed {
                        count: indices.len() + 1,
                    };
                }
                Posting::Retained(indices) => indices.push(index),
                Posting::Suppressed { count } => *count += 1,
            }
        }
        self.paths.push(path);
    }

    fn inspect(&self, seed: &BTreeSet<String>) -> RelationshipNeighborhood {
        let indices = seed
            .iter()
            .filter_map(|id| self.by_observation.get(id))
            .chain(
                seed.iter()
                    .filter_map(|id| self.subjects_by_observation.get(id))
                    .filter_map(|subject| self.by_subject.get(subject)),
            )
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>();
        let mut oversized = BTreeSet::new();
        let mut largest_omitted_posting = 0;
        let mut paths_omitted_by_degree = 0;
        let mut paths = Vec::new();
        for index in indices {
            let path = &self.paths[index];
            if let Some(key) = path.posting_key()
                && let Some(Posting::Suppressed { count }) = self.postings.get(&key)
            {
                oversized.insert(key);
                largest_omitted_posting = largest_omitted_posting.max(*count);
                paths_omitted_by_degree += 1;
                continue;
            }
            paths.push(path.clone());
        }
        paths.sort_by(|a, b| a.witness_id.cmp(&b.witness_id));
        let paths_omitted_by_limit = paths.len().saturating_sub(self.max_paths);
        paths.truncate(self.max_paths);
        RelationshipNeighborhood {
            observations_generation: self.observations_generation.clone(),
            evidence_generation: self.evidence_generation.clone(),
            paths,
            oversized_postings: oversized.len(),
            largest_omitted_posting,
            paths_omitted_by_degree,
            paths_omitted_by_limit,
            restricted_observations: seed.intersection(&self.restricted_observations).count(),
        }
    }
}

struct RegistryView {
    bindings: registry::relations::Bindings,
    metadata: SessionSolveRegistry,
    path: std::path::PathBuf,
    definition_hash: String,
    by_key: BTreeMap<String, Vec<SnapshotEntry>>,
    canonical_ids: BTreeSet<String>,
    superseded: BTreeSet<String>,
}

impl RegistryView {
    fn canonical(&self, kind: &str, id: &str) -> BoundEndpoint {
        let status = if self.superseded.contains(id) {
            "superseded"
        } else if self.canonical_ids.contains(id) {
            "bound"
        } else {
            "absent"
        };
        let mut result = BoundEndpoint::unseen(kind, status);
        result.display = Some(id.to_string());
        if status == "bound" {
            result.canonical = Some(CanonicalEndpoint {
                kind: kind.to_string(),
                registry_id: self.metadata.id.clone(),
                registry_version: self.metadata.version.clone(),
                snapshot_hash: self.metadata.snapshot_hash.clone(),
                canonical_id: id.to_string(),
            });
        }
        result
    }
}

fn refusal(message: impl Into<String>) -> Refusal {
    explain_refusal(
        message.into(),
        json!({"writes_performed": false}),
        "Check the relationship profile and bound registry, then rerun canon session explain",
    )
}

fn scalar(value: &Value) -> Option<String> {
    let value = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!value.is_empty() && !is_placeholder(&value)).then_some(value)
}

fn field(row: &Value, path: &str) -> Option<String> {
    let (section, name) = path.split_once('.')?;
    scalar(row.get(section)?.get(name)?)
}

fn bind(
    row: &Value,
    kind: &str,
    binding: &Binding,
    registries: &BTreeMap<String, RegistryView>,
) -> Result<BoundEndpoint, Refusal> {
    let Some(registry) = registries.get(kind) else {
        return Ok(BoundEndpoint::unseen(kind, "unbound_registry"));
    };
    match binding {
        Binding::CanonicalId { field: name } => Ok(field(row, name).map_or_else(
            || BoundEndpoint::unseen(kind, "missing_key"),
            |id| registry.canonical(kind, &id),
        )),
        Binding::ScopedKey {
            field: name,
            rule_id,
            scope,
        } => {
            let Some(key) = field(row, name) else {
                return Ok(BoundEndpoint::unseen(kind, "missing_key"));
            };
            let mut bindings = Vec::new();
            for (&dimension, name) in scope {
                let Some(value) = field(row, name) else {
                    return Ok(BoundEndpoint::unseen(kind, "missing_scope"));
                };
                bindings.push(ScopeDimensionBinding {
                    dimension: ScopeDimensionRef::Core { dimension },
                    binding: ScopeBinding::Exact { value },
                });
            }
            let scope = finalize_scope(
                IdentityScope {
                    dimensions: bindings,
                },
                None,
            )
            .map_err(|error| refusal(error.to_string()))?;
            let ids = registry
                .by_key
                .get(&key)
                .into_iter()
                .flatten()
                .filter(|entry| &entry.rule_id == rule_id && entry.scope.as_ref() == Some(&scope))
                .map(|entry| &entry.canonical_id)
                .collect::<BTreeSet<_>>();
            let mut result = match ids.len() {
                0 => BoundEndpoint::unseen(kind, "absent"),
                1 => registry.canonical(kind, ids.first().expect("one mapping")),
                _ => BoundEndpoint::unseen(kind, "ambiguous"),
            };
            result.key = Some(key);
            result.scope = Some(scope);
            Ok(result)
        }
    }
}

fn time_value(text: &str) -> Option<String> {
    if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Some(date.format("%Y-%m-%d").to_string());
    }
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|stamp| {
            stamp
                .to_utc()
                .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
        })
}

fn validity(row: &Value, spec: Option<&TimeFields>) -> Validity {
    let time = |name| field(row, name).and_then(|text| time_value(&text));
    match spec {
        Some(TimeFields::Instant { field }) => {
            time(field).map_or(Validity::Unknown, |at| Validity::Instant { at })
        }
        Some(TimeFields::Interval { start, end }) => match (time(start), time(end)) {
            (Some(start), Some(end)) if start.len() == end.len() && start <= end => {
                Validity::Interval {
                    interval: TimeInterval {
                        start_at: Some(start),
                        end_at: Some(end),
                        ..TimeInterval::default()
                    },
                }
            }
            _ => Validity::Unknown,
        },
        None => Validity::Unknown,
    }
}

fn validate_profile(profile: &Profile) -> Result<(), Refusal> {
    let valid_field = |path: &str| {
        path.split_once('.').is_some_and(|(section, name)| {
            matches!(section, "context" | "attrs" | "keys") && !name.trim().is_empty()
        })
    };
    let valid_binding = |binding: &Binding| match binding {
        Binding::CanonicalId { field } => valid_field(field),
        Binding::ScopedKey {
            field,
            rule_id,
            scope,
        } => {
            valid_field(field)
                && !rule_id.trim().is_empty()
                && !scope.is_empty()
                && scope.values().all(|field| valid_field(field))
        }
    };
    if profile.max_posting_size == 0 || profile.max_paths == 0 || profile.max_paths > 1000 {
        return Err(refusal(
            "Relationship profiles need a positive max_posting_size and max_paths between 1 and 1000",
        ));
    }
    if let Some(discovery) = &profile.discovery
        && (discovery.max_pair_checks == 0
            || discovery.max_candidates == 0
            || discovery.review_slots == 0
            || discovery.review_slots > discovery.max_candidates
            || discovery.min_shared_neighbors < 2
            || discovery.bridge.as_ref().is_some_and(|b| {
                b.relation.trim().is_empty() || b.role.as_ref().is_some_and(|r| r.trim().is_empty())
            }))
    {
        return Err(refusal(
            "Relationship discovery needs positive work and candidate limits, review_slots within max_candidates, and at least two shared neighbors",
        ));
    }
    if !profile.subjects.values().all(valid_binding) {
        return Err(refusal("Invalid subject binding in relationship profile"));
    }
    for rule in &profile.rules {
        let time_ok = match &rule.time {
            Some(TimeFields::Instant { field }) => valid_field(field),
            Some(TimeFields::Interval { start, end }) => valid_field(start) && valid_field(end),
            None => true,
        };
        if rule.subject_kind.trim().is_empty()
            || rule.neighbor.kind.trim().is_empty()
            || rule.relation.trim().is_empty()
            || !rule.when.keys().all(|path| valid_field(path))
            || !rule
                .neighbor
                .observation_id
                .as_deref()
                .is_none_or(valid_field)
            || !rule.neighbor.display.as_deref().is_none_or(valid_field)
            || !rule.neighbor.binding.as_ref().is_none_or(valid_binding)
            || !time_ok
        {
            return Err(refusal(format!(
                "Invalid fields in relationship rule '{}'",
                rule.relation
            )));
        }
    }
    Ok(())
}

fn registry_fingerprint(path: &Path) -> Result<(SessionSolveRegistry, String), Refusal> {
    let definition_path = path.join("registry.json");
    let bytes = fs::read(&definition_path).map_err(|error| refusal(error.to_string()))?;
    let definition: Value =
        serde_json::from_slice(&bytes).map_err(|error| refusal(error.to_string()))?;
    let id = definition["id"]
        .as_str()
        .ok_or_else(|| refusal("Registry metadata has no ID"))?;
    let version = definition["version"]
        .as_str()
        .ok_or_else(|| refusal("Registry metadata has no version"))?;
    let metadata = SessionSolveRegistry {
        id: id.into(),
        version: version.into(),
        snapshot_hash: registry_snapshot_hash(path, id, version)?,
        escrow_snapshot_hash: registry_escrow_snapshot_hash(path)?,
    };
    if fs::read(definition_path).map_err(|error| refusal(error.to_string()))? != bytes {
        return Err(refusal(
            "Registry changed while checking relationship fingerprints",
        ));
    }
    Ok((metadata, hash_bytes(&bytes)))
}

pub(crate) fn discovery_registry_is_current(
    manifest: &SessionManifest,
    solve: &SessionSolveArtifact,
) -> Result<bool, Refusal> {
    let Some(discovery) = &solve.relationship_discovery else {
        return Ok(true);
    };
    let mut current = Vec::new();
    for binding in &manifest.registries {
        let (fingerprint, definition_hash) = registry_fingerprint(Path::new(&binding.path))?;
        if discovery.registry_definition_hashes.get(&binding.kind) != Some(&definition_hash) {
            return Ok(false);
        }
        current.push((binding.kind.clone(), fingerprint));
    }
    Ok(aggregate_registry_metadata(&current) == solve.inputs.registry)
}

fn load_registries(manifest: &SessionManifest) -> Result<BTreeMap<String, RegistryView>, Refusal> {
    manifest
        .registries
        .iter()
        .map(|binding| {
            let path = std::path::PathBuf::from(&binding.path);
            // Take the same fingerprint the solve pins. Read it again after all
            // relation witnesses have been built so a changed registry cannot be shown.
            let (metadata, definition_hash) = registry_fingerprint(&path)?;
            let (meta, entries) =
                registry::read_lookup_entries(&path).map_err(|error| refusal(error.to_string()))?;
            if meta.id != binding.id || meta.id != metadata.id || meta.version != metadata.version {
                return Err(refusal("Registry changed during relationship inspection"));
            }
            let superseded = registry::read_successions(&path).into_keys().collect();
            let mut by_key = BTreeMap::<String, Vec<SnapshotEntry>>::new();
            let mut canonical_ids = BTreeSet::new();
            for entry in entries {
                canonical_ids.insert(entry.canonical_id.clone());
                by_key.entry(entry.input.clone()).or_default().push(entry);
            }
            Ok((
                binding.kind.clone(),
                RegistryView {
                    bindings: registry::relations::Bindings::load(&path)?,
                    metadata,
                    path,
                    definition_hash,
                    by_key,
                    canonical_ids,
                    superseded,
                },
            ))
        })
        .collect()
}

fn load_rows(snapshot: &EntityPublicationSnapshot) -> Result<BTreeMap<String, Value>, Refusal> {
    let mut rows = BTreeMap::new();
    for path in snapshot
        .logical_paths()
        .filter(|path| path.starts_with("observations/") && path.ends_with(".jsonl"))
    {
        let bytes = snapshot
            .read_logical_file(path)
            .ok_or_else(|| refusal(format!("Missing observation shard {path}")))?;
        let text = std::str::from_utf8(bytes).map_err(|error| refusal(error.to_string()))?;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let row: Value =
                serde_json::from_str(line).map_err(|error| refusal(error.to_string()))?;
            let id = row["obs_id"]
                .as_str()
                .ok_or_else(|| refusal("Observation has no obs_id"))?;
            rows.insert(id.to_string(), row);
        }
    }
    Ok(rows)
}

pub(super) fn restricted(row: &Value) -> bool {
    row.get("sensitivity")
        .or_else(|| row["source"].get("sensitivity"))
        .and_then(Value::as_str)
        .is_some_and(|value| !matches!(value.trim(), "" | "public" | "not_public"))
}

fn source_provenance(row: &Value) -> Value {
    let source = &row["source"];
    let mut fields = [
        "channel",
        "id",
        "file",
        "row_id",
        "locator",
        "content_hash",
        "lineage",
        "ancestry",
    ]
    .iter()
    .filter_map(|name| {
        source
            .get(name)
            .map(|value| (name.to_string(), value.clone()))
    })
    .collect::<serde_json::Map<_, _>>();
    fields.insert(
        "sensitivity".to_string(),
        json!(effective_sensitivity(
            row.get("sensitivity")
                .or_else(|| source.get("sensitivity"))
                .and_then(Value::as_str)
        )),
    );
    Value::Object(fields)
}

fn persisted_path(
    fact: &DirectedRelationFact,
    owner: &RegistryView,
    registries: &BTreeMap<String, RegistryView>,
    index: &mut RelationshipIndex,
) {
    let kind_name = |entity_type: &RelationEntityTypeRef| match entity_type {
        RelationEntityTypeRef::Core { class } => format!("{class:?}").to_ascii_lowercase(),
        RelationEntityTypeRef::Extension { value, .. } => value.clone(),
    };
    let canonical = |raw: &str, entity_type: &RelationEntityTypeRef| {
        let kind = kind_name(entity_type);
        let (registry_id, id) = if owner.canonical_ids.contains(raw) {
            (owner.metadata.id.as_str(), raw)
        } else {
            raw.split_once(':').unwrap_or((&owner.metadata.id, raw))
        };
        let binding = registries.iter().find(|(binding_kind, registry)| {
            registry.metadata.id == registry_id
                && crate::registry_lint::normalize_grain(binding_kind)
                    == crate::registry_lint::normalize_grain(&kind)
        });
        binding.map_or_else(
            || {
                let mut endpoint = BoundEndpoint::unseen(&kind, "unbound_registry");
                endpoint.display = Some(raw.to_string());
                endpoint
            },
            |(kind, registry)| {
                let endpoint = crate::temporal::relation::RelationEndpoint {
                    identity_id: id.to_string(),
                    entity_type: entity_type.clone(),
                };
                match registry.bindings.resolve(&endpoint) {
                    Ok(resolved) => registry.canonical(kind, &resolved),
                    Err(reason) => BoundEndpoint::unseen(kind, reason),
                }
            },
        )
    };
    let subject = canonical(&fact.subject.identity_id, &fact.subject.entity_type);
    let object = canonical(&fact.object.identity_id, &fact.object.entity_type);
    let (relation, role, aggregated_role) = match &fact.relation {
        RelationKindRef::Core { class } => (format!("{class:?}").to_ascii_lowercase(), None, false),
        RelationKindRef::Extension {
            value, vocabulary, ..
        } => {
            let role = vocabulary == crate::session::DECLARED_ROLE_VOCABULARY
                || ROLE_RELATIONS.contains(&value.as_str());
            (
                value.clone(),
                role.then(|| value.clone()),
                role && fact.provenance.source_system == "canon.entity.session",
            )
        }
    };
    let validity = if !aggregated_role
        && (fact.valid_time.start_at.is_some() || fact.valid_time.end_at.is_some())
    {
        Validity::Interval {
            interval: fact.valid_time.clone(),
        }
    } else {
        Validity::Unknown
    };
    let verified = index
        .discovery
        .as_ref()
        .and_then(|d| d.bridge.as_ref())
        .is_some_and(|bridge| {
            bridge.relation == relation
                && bridge.role == role
                && bridge.verifies(fact, &owner.metadata.id, &relation)
        });
    for (direction, from, neighbor) in [
        (Direction::Outgoing, &subject, &object),
        (Direction::Incoming, &object, &subject),
    ] {
        if let Some(subject) = &from.canonical {
            let witness_id = format!("{}:{:?}:{}", owner.metadata.id, direction, fact.relation_id);
            if verified {
                index.verified_bridges.insert(witness_id.clone());
            }
            index.insert(RelationshipWitness {
                witness_id,
                observation_id: None,
                subject_kind: from.kind.clone(),
                subject: Some(subject.clone()),
                relation: relation.clone(),
                direction,
                role: role.clone(),
                neighbor: neighbor.clone(),
                validity: validity.clone(),
                provenance: json!({"relation_id": fact.relation_id, "source": fact.provenance,
                    "registry_id": owner.metadata.id, "snapshot_hash": owner.metadata.snapshot_hash,
                    "sensitivity": effective_sensitivity(None)}),
            });
        }
    }
}

fn related_assertions(
    evidence: &[EvidenceRecord],
    suppressed: &BTreeSet<String>,
    rows: &BTreeMap<String, Value>,
    profile: &Profile,
    registries: &BTreeMap<String, RegistryView>,
    contradicted: &BTreeSet<&str>,
    index: &mut RelationshipIndex,
) -> Result<BTreeSet<String>, Refusal> {
    let mut recovered = BTreeSet::new();
    for record in evidence.iter().filter(|record| {
        record.operator.operator_id == "related" && !suppressed.contains(&record.evidence_id)
    }) {
        let EvidenceTarget::Pair { left_id, right_id } = &record.target else {
            continue;
        };
        let subject = relation_subject_node(record, left_id, right_id, left_id, right_id);
        let object = if subject == *left_id {
            right_id
        } else {
            left_id
        };
        for (direction, from, other) in [
            (Direction::Outgoing, subject.as_str(), object.as_str()),
            (Direction::Incoming, object.as_str(), subject.as_str()),
        ] {
            let Some(row) = rows.get(from).filter(|row| !restricted(row)) else {
                continue;
            };
            let subject_kind = row["entity_type"].as_str().unwrap_or_default().to_string();
            let neighbor = if let Some(other_row) = rows.get(other) {
                let kind = other_row["entity_type"].as_str().unwrap_or_default();
                if restricted(other_row) {
                    BoundEndpoint::unseen(kind, "restricted")
                } else {
                    let mut neighbor = if contradicted.contains(other) {
                        BoundEndpoint::unseen(kind, "contradicted")
                    } else if let Some(binding) = profile.subjects.get(kind) {
                        bind(other_row, kind, binding, registries)?
                    } else {
                        BoundEndpoint::unseen(kind, "unbound")
                    };
                    neighbor.observation_id = Some(other.to_string());
                    neighbor.display = other_row["surface"].as_str().map(str::to_string);
                    neighbor
                }
            } else if let Some(id) = other
                .strip_prefix("registry:")
                .filter(|id| !id.contains(':'))
            {
                let mut candidates = registries
                    .iter()
                    .map(|(kind, registry)| registry.canonical(kind, id))
                    .filter(|endpoint| endpoint.status != "absent");
                match (candidates.next(), candidates.next()) {
                    (Some(endpoint), None) => endpoint,
                    (Some(_), Some(_)) => BoundEndpoint::unseen("unknown", "ambiguous"),
                    _ => BoundEndpoint::unseen("unknown", "absent"),
                }
            } else {
                BoundEndpoint::unseen("unknown", "unbound")
            };
            let validity = record
                .temporal_scope
                .as_ref()
                .map_or(Validity::Unknown, |scope| {
                    if scope.start_at.is_some() || scope.end_at.is_some() {
                        Validity::Interval {
                            interval: TimeInterval {
                                start_at: scope.start_at.clone(),
                                end_at: scope.end_at.clone(),
                                ..TimeInterval::default()
                            },
                        }
                    } else if let Some(at) = &scope.as_of {
                        Validity::Instant { at: at.clone() }
                    } else {
                        Validity::Unknown
                    }
                });
            let provenance = if neighbor.status == "restricted" {
                json!({"evidence_id": record.evidence_id, "sensitivity": "restricted"})
            } else {
                json!({"evidence_id": record.evidence_id, "sources": record.provenance,
                    "lineage": extension_value(record, "lineage"), "ancestry": extension_value(record, "ancestry"),
                    "observation_source": source_provenance(row)})
            };
            index.insert(RelationshipWitness {
                witness_id: format!("{}:{direction:?}", record.evidence_id),
                observation_id: Some(from.to_string()),
                subject_kind,
                subject: index.subjects_by_observation.get(from).cloned(),
                relation: relation_value(record),
                direction,
                role: None,
                neighbor,
                validity,
                provenance,
            });
            recovered.insert(record.evidence_id.clone());
        }
    }
    Ok(recovered)
}

pub(crate) fn inspect_relationships(
    profile_path: &Path,
    snapshot: &EntityPublicationSnapshot,
    manifest: &SessionManifest,
    solve: &SessionSolveArtifact,
    evidence: &[EvidenceRecord],
    seed: &BTreeSet<String>,
) -> Result<RelationshipNeighborhood, Refusal> {
    let bindings = solve
        .relationship_discovery
        .as_ref()
        .map(|d| d.neighbor_bindings.clone())
        .unwrap_or_default();
    Ok(
        load_relationship_index(profile_path, snapshot, manifest, solve, evidence, bindings)?
            .inspect(seed),
    )
}

pub(crate) fn load_relationship_index(
    profile_path: &Path,
    snapshot: &EntityPublicationSnapshot,
    manifest: &SessionManifest,
    solve: &SessionSolveArtifact,
    evidence: &[EvidenceRecord],
    bindings: BTreeMap<String, GroundedBinding>,
) -> Result<RelationshipIndex, Refusal> {
    let bytes = fs::read(profile_path)
        .map_err(|error| refusal(format!("Unable to read relationship profile: {error}")))?;
    let mut profile: Profile = serde_yaml::from_slice(&bytes)
        .map_err(|error| refusal(format!("Invalid relationship profile: {error}")))?;
    if let Some(bridge) = profile.discovery.as_mut().and_then(|d| d.bridge.as_mut()) {
        if bridge.closures.as_os_str().is_empty() {
            return Err(refusal("A bridge needs an evidence-closure directory"));
        }
        if let Some(parent) = profile_path.parent() {
            bridge.closures = parent.join(&bridge.closures);
        }
    }
    validate_profile(&profile)?;
    let rows = load_rows(snapshot)?;
    let registries = load_registries(manifest)?;
    let metadata = manifest
        .registries
        .iter()
        .map(|binding| {
            (
                binding.kind.clone(),
                registries[&binding.kind].metadata.clone(),
            )
        })
        .collect::<Vec<_>>();
    if aggregate_registry_metadata(&metadata) != solve.inputs.registry {
        return Err(refusal(
            "Relationship inspection requires a solve over the current registry snapshots",
        ));
    }
    let mut index = RelationshipIndex::new(&profile, solve);
    if profile
        .discovery
        .as_ref()
        .is_some_and(|d| d.expand_accepted_neighbors)
    {
        index.neighbor_bindings = bindings;
    }
    index.profile_hash = hash_bytes(&bytes);
    index.registry_definition_hashes = registries
        .iter()
        .map(|(kind, registry)| (kind.clone(), registry.definition_hash.clone()))
        .collect();
    let contradicted = solve
        .contradictions
        .iter()
        .flat_map(|fact| fact.obs_ids.iter().map(String::as_str))
        .collect::<BTreeSet<_>>();
    for (id, row) in &rows {
        if restricted(row) {
            index.restricted_observations.insert(id.clone());
            continue;
        }
        let kind = row["entity_type"].as_str().unwrap_or_default();
        if !contradicted.contains(id.as_str())
            && let Some(binding) = profile.subjects.get(kind)
            && let Some(subject) = bind(row, kind, binding, &registries)?.canonical
        {
            index.subjects_by_observation.insert(id.clone(), subject);
        }
        for rule in &profile.rules {
            if rule.subject_kind != kind
                || !rule
                    .when
                    .iter()
                    .all(|(path, value)| field(row, path).as_ref() == Some(value))
            {
                continue;
            }
            let observation_id = rule
                .neighbor
                .observation_id
                .as_deref()
                .and_then(|path| field(row, path));
            let unbound_display = if rule.neighbor.binding.is_none() && observation_id.is_none() {
                rule.neighbor
                    .display
                    .as_deref()
                    .and_then(|path| field(row, path))
            } else {
                None
            };
            let witness_target = (
                &rule.neighbor.kind,
                observation_id.as_deref(),
                unbound_display,
                rule.neighbor
                    .binding
                    .as_ref()
                    .map(|binding| binding.witness_key(row)),
            );
            let validity = validity(row, rule.time.as_ref());
            // Pin the source fact independently of the registry binding. A
            // later solve that resolves this endpoint must see the same witness.
            let witness_id = hash_bytes(
                &serde_json::to_vec(&(
                    id,
                    &rule.relation,
                    rule.direction,
                    &rule.role,
                    witness_target,
                    &validity,
                ))
                .map_err(|error| refusal(error.to_string()))?,
            );
            let linked = observation_id.as_ref().and_then(|id| rows.get(id));
            let mut neighbor = if linked.is_some_and(restricted) {
                BoundEndpoint::unseen(&rule.neighbor.kind, "restricted")
            } else if observation_id
                .as_deref()
                .is_some_and(|id| contradicted.contains(id))
                || linked
                    .and_then(|other| other["entity_type"].as_str())
                    .is_some_and(|kind| {
                        crate::registry_lint::normalize_grain(kind)
                            != crate::registry_lint::normalize_grain(&rule.neighbor.kind)
                    })
            {
                BoundEndpoint::unseen(&rule.neighbor.kind, "contradicted")
            } else {
                rule.neighbor.binding.as_ref().map_or_else(
                    || Ok(BoundEndpoint::unseen(&rule.neighbor.kind, "unbound")),
                    |binding| bind(row, &rule.neighbor.kind, binding, &registries),
                )?
            };
            if let Some(expected) = &neighbor.canonical
                && let Some(other) = linked
                && let Some(binding) = other["entity_type"]
                    .as_str()
                    .and_then(|kind| profile.subjects.get(kind))
                && let Some(actual) =
                    bind(other, &rule.neighbor.kind, binding, &registries)?.canonical
                && actual != *expected
            {
                neighbor.status = "contradicted";
                neighbor.canonical = None;
            }
            if neighbor.status != "restricted" {
                if neighbor.status == "unbound"
                    && let Some(link) = observation_id.as_ref()
                    && let Some(proof) = index.neighbor_bindings.get(link)
                    && !proof.observation_ids.contains(id)
                    && let Some(registry) = registries.get(&rule.neighbor.kind)
                {
                    neighbor.status = "accepted_cluster";
                    neighbor.proof = Some(proof.clone());
                    neighbor.canonical = Some(CanonicalEndpoint {
                        kind: rule.neighbor.kind.clone(),
                        registry_id: registry.metadata.id.clone(),
                        registry_version: registry.metadata.version.clone(),
                        snapshot_hash: registry.metadata.snapshot_hash.clone(),
                        canonical_id: format!("session:{}", proof.cluster),
                    });
                }
                neighbor.observation_id = observation_id;
                if let Some(display) = rule
                    .neighbor
                    .display
                    .as_deref()
                    .and_then(|path| field(row, path))
                {
                    neighbor.display = Some(display);
                }
            }
            index.insert(RelationshipWitness {
                witness_id,
                observation_id: Some(id.clone()),
                subject_kind: kind.to_string(),
                subject: index.subjects_by_observation.get(id).cloned(),
                relation: rule.relation.clone(),
                direction: rule.direction,
                role: rule.role.clone(),
                neighbor,
                validity,
                provenance: source_provenance(row),
            });
        }
    }
    let recovered = related_assertions(
        evidence,
        &solve.suppressed_relation_evidence_ids,
        &rows,
        &profile,
        &registries,
        &contradicted,
        &mut index,
    )?;
    for registry in registries.values() {
        let path = registry.path.join("relations.jsonl");
        match fs::read(&path) {
            Ok(bytes) => {
                for (i, fact) in crate::session::parse_relation_lines(&bytes, &path)?
                    .into_iter()
                    .enumerate()
                {
                    registry.bindings.check(&registry.path, &fact, i + 1)?;
                    if fact.provenance.fragment.as_ref().is_some_and(|fragment| {
                        fact.provenance.source_system == "canon.entity.session"
                            && fragment.split(',').all(|id| recovered.contains(id))
                    }) {
                        continue;
                    }
                    persisted_path(&fact, registry, &registries, &mut index);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(refusal(error.to_string())),
        }
        let metadata = &registry.metadata;
        if registry_snapshot_hash(&registry.path, &metadata.id, &metadata.version)?
            != metadata.snapshot_hash
            || registry_escrow_snapshot_hash(&registry.path)? != metadata.escrow_snapshot_hash
            || hash_bytes(
                &fs::read(registry.path.join("registry.json"))
                    .map_err(|error| refusal(error.to_string()))?,
            ) != registry.definition_hash
        {
            return Err(refusal("Registry changed during relationship inspection"));
        }
    }
    if let Some(bridge) = profile
        .discovery
        .as_ref()
        .and_then(|settings| settings.bridge.as_ref())
    {
        index.expand_bridge(bridge)?;
    }
    Ok(index)
}
