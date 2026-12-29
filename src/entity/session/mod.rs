#![forbid(unsafe_code)]

//! The evidence-session rule table and deterministic solve.
//!
//! Session solve deliberately owns the session-specific tier policy while it
//! reuses the entity signed graph and component evaluator. It does not
//! introduce a second union-find or a second graph implementation.

use crate::{
    InputFormat, InputValues, Refusal, RefusalCode, SpecialReason,
    entity::runtime::{AnchorValue, CannotLinkFact, PendingClusterRecord},
    entity::{
        edge::{EdgeEvidenceHit, build_edge_evidence_record},
        evidence_ir::{EvidenceAuthorityBasis, EvidenceRecord},
        graph::{SignedEvidenceGraphInput, SurfaceIncumbentId, build_signed_evidence_graph},
        publication::{
            EntityPublicationFileInput, EntityPublicationRequest, EntityPublicationSnapshot,
            EntityPublicationUpstreamRef, open_current_stream_generation, publish_stream_patch,
        },
        score::{ScoreLane, ScoreUnits},
        session_relationships::{RelationshipDiscovery, load_relationship_index},
        solve::{
            SolveBudgetAction, SolveBudgetConfig, SolveComponentBudgetInput,
            evaluate_signed_graph_components, evaluate_solve_component_budget,
        },
    },
    keys::KeyNamespace,
    lookup,
    namekit::legal_suffix::{LegalSuffixProfile, analyze_legal_suffixes},
    registry,
    session::{
        self, SESSION_EVIDENCE_STREAM_ID, SESSION_MANIFEST_STREAM_ID,
        SESSION_OBSERVATIONS_STREAM_ID, SessionCommitAlias, SessionCommitClosure,
        SessionCommitEntry, SessionCommitRegistryExpectation, SessionCommitRelation,
        SessionCommitRelationEndpoint, SessionCommitSkipped, SessionManifest,
        SessionRegistryMemoryWrite, registries,
    },
    temporal::relation::{
        DirectedRelationFact, IntervalBoundary, RelationKindRef, TimeInterval, finalize_relation,
    },
    witness::hash_bytes,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
};

mod key_conflict;
pub mod party;
pub mod place;
mod requirements;
pub(crate) use requirements::preview;
pub use requirements::{Alternative, EvidenceRequirements, Support};
pub mod rules;
mod settle;
mod status;
pub use key_conflict::SharedKey;
use rules::{SessionRules, TIER_A_TYPES, TIER_B_TYPES, parse_rules};
pub use settle::SessionSolveAmbiguousKey;
pub use status::{
    SESSION_STATUS_VERSION, SessionStatusOutput, SessionStatusRequest, session_status,
};

pub(crate) const DISCOVERY_ELIGIBILITY_PATH: &str = "solve/discovery-evidence-ids.json";
pub const SESSION_SOLVE_VERSION: &str = "canon.entity.session.solve.v1";
pub const SESSION_SOLVE_STREAM_ID: &str = "entity-session-solve";
const SESSION_PUBLICATION_STAGE: &str = "session";

const RELATION_TYPES: &[&str] = &["related"];
/// Hard anti-merge evidence: `distinct` and the place vetoes in
/// `place::PLACE_VETO_TYPES`.
const DISTINCT_TYPES: &[&str] = &[
    "distinct",
    "conflicting_authoritative_apn",
    "disjoint_parcels",
    "grain_mismatch",
];
pub(super) const ROLE_RELATIONS: &[&str] =
    &["sponsor_of", "guarantor_of", "borrower_of", "trustee_of"];
const CROSS_ENTITY_TYPE_EVIDENCE_REASON: &str = "cross_entity_type_evidence";

#[derive(Debug, Clone)]
pub struct SessionSolveRequest {
    pub session: PathBuf,
    pub rules: PathBuf,
    pub relationship_profile: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct EntitySessionCommitRequest {
    pub session: PathBuf,
    pub next_version: Option<String>,
    pub bump: Option<registry::RegistryVersionBump>,
    /// `--expect-base`: the registry content_hash the driver synced, or
    /// `kind=hash,kind=hash` for several registries.
    pub expect_base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveInputs {
    pub observations_generation: String,
    pub evidence_generation: Option<String>,
    pub rules_hash: String,
    pub registry: SessionSolveRegistry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveRegistry {
    pub id: String,
    pub version: String,
    pub snapshot_hash: String,
    #[serde(default)]
    pub escrow_snapshot_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SessionSolveSummary {
    pub cluster_count: usize,
    pub node_count: usize,
    pub accepted_tier_a: usize,
    pub accepted_tier_b: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub accepted_standalone_policy: usize,
    pub review: usize,
    pub contradiction: usize,
    pub standalone: usize,
    pub resolved_existing: usize,
    pub relations: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub suppressed_same_incumbent_relations: usize,
    #[serde(default)]
    pub suppressed_by_relation: usize,
    #[serde(default)]
    pub suppressed_by_cannot_link: usize,
    #[serde(default)]
    pub review_new: usize,
    #[serde(default)]
    pub review_known: usize,
    pub dangling_evidence: usize,
    pub oversized_cluster: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveCluster {
    pub cluster_id: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    pub surfaces: Vec<String>,
    pub observation_count: usize,
    pub keys: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub incumbent_canonical_id: Option<String>,
    pub accepting_evidence_ids: Vec<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflict_reasons: Vec<String>,
}

pub(crate) fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl SessionSolveCluster {
    fn is_accepted(&self) -> bool {
        self.outcome == "accepted" && matches!(self.tier.as_deref(), Some("A" | "B" | "POLICY"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveReview {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<EvidenceRequirements>,
    pub left_surface: String,
    pub right_surface: String,
    pub evidence_types: Vec<String>,
    pub lineage_count: usize,
    pub missing: String,
    #[serde(default)]
    pub known_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrow_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveRelation {
    pub left_surface: String,
    pub right_surface: String,
    #[serde(default)]
    pub subject_surface: String,
    #[serde(default)]
    pub object_surface: String,
    pub relation: String,
    pub evidence_ids: Vec<String>,
    #[serde(default)]
    pub subject_entity_type: String,
    #[serde(default)]
    pub object_entity_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_external_id: Option<String>,
    #[serde(default)]
    pub valid_time: TimeInterval,
    /// True when `relation` is a role the session rules declared (`roles`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declared_role: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveContradiction {
    pub reason: String,
    pub surfaces: Vec<String>,
    pub obs_ids: Vec<String>,
    pub evidence_ids: Vec<String>,
}

/// A spelling the source scopes to a role: written at commit as an entry
/// scoped role=R on the unit's id, never as an unscoped alias.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveScopedAlias {
    pub surface: String,
    pub role: String,
    pub unit_surface: String,
    pub entity_type: String,
    pub evidence_id: String,
}

/// A unit inside a firm: its own entity, `part_of` the firm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveUnit {
    pub unit_surface: String,
    pub part_of_surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    /// surface_pattern or asserted_relation.
    pub evidence: String,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveArtifact {
    pub version: String,
    pub inputs: SessionSolveInputs,
    pub authoritative_keys: Vec<String>,
    /// Non-authoritative namespaces the rule table lists under
    /// `commit.key_namespaces`: their values are written as key aliases too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commit_key_namespaces: Vec<String>,
    pub summary: SessionSolveSummary,
    pub clusters: Vec<SessionSolveCluster>,
    pub review: Vec<SessionSolveReview>,
    pub relations: Vec<SessionSolveRelation>,
    /// Retain the original assertions for explain, without treating them as
    /// directed edges in the solve, commit plan or relationship index.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub suppressed_relation_evidence_ids: BTreeSet<String>,
    pub contradictions: Vec<SessionSolveContradiction>,
    pub standalone_count: usize,
    pub dangling_evidence_count: usize,
    pub derived_evidence: Vec<crate::entity::evidence_ir::EvidenceRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship_discovery: Option<RelationshipDiscovery>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scoped_aliases: Vec<SessionSolveScopedAlias>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub units: Vec<SessionSolveUnit>,
    /// Spellings shared by different authoritative keys, split into one
    /// entity per key (`standalone.split_shared_names`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_names: Vec<session::SessionSharedName>,
    /// Authoritative key values a reviewed `distinct` showed two entities to
    /// share. None of them resolves to either entity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambiguous_keys: Vec<SessionSolveAmbiguousKey>,
    /// Cluster ID -> constrained key namespace -> key shared by all its carriers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub key_pairings: BTreeMap<String, BTreeMap<String, SharedKey>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionSolveOutput {
    #[serde(flatten)]
    pub artifact: SessionSolveArtifact,
    pub generation_id: String,
    pub artifact_path: String,
}

impl SessionSolveOutput {
    pub fn render_summary(&self) -> String {
        let summary = &self.artifact.summary;
        format!(
            "clusters={} tier_a={} tier_b={}{} review={} review_new={} review_known={} contradiction={} standalone={} resolved_existing={} relations={} suppressed_by_relation={} suppressed_by_cannot_link={} dangling_evidence={} oversized_cluster={} generation={}",
            summary.cluster_count,
            summary.accepted_tier_a,
            summary.accepted_tier_b,
            render_policy_count(summary.accepted_standalone_policy),
            summary.review,
            summary.review_new,
            summary.review_known,
            summary.contradiction,
            summary.standalone,
            summary.resolved_existing,
            summary.relations,
            summary.suppressed_by_relation,
            summary.suppressed_by_cannot_link,
            summary.dangling_evidence,
            summary.oversized_cluster,
            self.generation_id,
        )
    }
}

fn render_policy_count(count: usize) -> String {
    if count == 0 {
        String::new()
    } else {
        format!(" standalone_policy={count}")
    }
}

#[derive(Debug, Clone)]
struct Observation {
    obs_id: String,
    entity_type: String,
    surface: String,
    node_key: String,
    keys: BTreeMap<String, String>,
    lineages: BTreeSet<String>,
    origin_components: BTreeSet<BTreeSet<String>>,
    /// context.role, the scope an incumbent lookup tries first.
    role: Option<String>,
}

#[derive(Debug, Clone)]
struct Node {
    surface: String,
    observation_ids: BTreeSet<String>,
    keys: BTreeMap<String, BTreeSet<String>>,
    observed_keys: BTreeMap<String, BTreeSet<String>>,
    incumbent_key_conflicts: BTreeSet<String>,
    incumbent_canonical_id: Option<String>,
}

#[derive(Debug, Clone)]
struct RegistryEndpoint {
    entity_type: String,
    node_key: String,
    surface: String,
    canonical_id: String,
    keys: BTreeMap<String, BTreeSet<String>>,
    alias_endpoint: bool,
}

#[derive(Debug, Clone)]
struct TargetInfo {
    node_key: String,
    entity_type: String,
    surface: String,
    origin_components: BTreeSet<BTreeSet<String>>,
    alias_endpoint: bool,
}

#[derive(Debug, Clone, Default)]
struct EdgeFacts {
    support: Vec<Support>,
    left: String,
    right: String,
    evidence_types: BTreeSet<String>,
    tier_b_origins: BTreeSet<BTreeSet<String>>,
    tier_b_evidence_ids: BTreeSet<String>,
    evidence_ids: BTreeSet<String>,
    obs_ids: BTreeSet<String>,
    hits: Vec<EdgeEvidenceHit>,
    relation: BTreeMap<(String, String, TimeInterval), BTreeSet<String>>,
    positive: bool,
    variant_of_incumbent: bool,
    /// A variant only once legal suffixes are stripped, where another committed
    /// ID has a name with the same stripped form.
    ambiguous_suffix_match: bool,
    authoritative_same_key: bool,
    trade_name: bool,
    ordinary_name_equivalent: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeTier {
    A,
    B,
    C,
}

#[derive(Debug, Clone, Deserialize)]
struct RawObservation {
    obs_id: String,
    entity_type: String,
    surface: String,
    #[serde(default)]
    keys: BTreeMap<String, Value>,
    #[serde(default)]
    attrs: BTreeMap<String, Value>,
    #[serde(default)]
    context: BTreeMap<String, Value>,
    #[serde(default)]
    source: RawObservationSource,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub(super) struct RawObservationSource {
    #[serde(default)]
    lineage: Option<String>,
    #[serde(default)]
    ancestry: Option<RawAncestry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawAncestry {
    status: String,
    #[serde(default)]
    origin_source_ids: Vec<String>,
}

pub fn solve(request: SessionSolveRequest) -> Result<SessionSolveOutput, Refusal> {
    let session = absolute_session_path(&request.session)?;
    let (rules, rules_hash) = parse_rules(&request.rules)?;
    let artifact = compute_solve(
        &session,
        rules,
        rules_hash,
        request.relationship_profile.as_deref(),
        Vec::new(),
    )?;
    publish_solve(&session, artifact, &request.rules)
}

struct ComputedSolve {
    artifact: SessionSolveArtifact,
    discovery_evidence_ids: Option<Vec<String>>,
}

fn compute_solve(
    session: &Path,
    rules: SessionRules,
    rules_hash: String,
    relationship_profile: Option<&Path>,
    extra: Vec<EvidenceRecord>,
) -> Result<ComputedSolve, Refusal> {
    let manifest = read_manifest(session)?;
    let observations_snapshot =
        open_required_stream(session, SESSION_OBSERVATIONS_STREAM_ID, "observations")?;
    let evidence_snapshot = open_optional_stream(session, SESSION_EVIDENCE_STREAM_ID)?;
    let role_relations = read_role_relations(&observations_snapshot, &rules.role_relations)?;
    let observations = read_observations(&observations_snapshot)?;
    // Each stream's raw shards are released once parsed; only its generation is
    // needed afterwards.
    let observations_generation = observations_snapshot.generation_id.clone();
    let relationship_snapshot = relationship_profile.map(|_| observations_snapshot);
    let (evidence, evidence_generation) = match evidence_snapshot {
        Some(snapshot) => (read_evidence(&snapshot)?, Some(snapshot.generation_id)),
        None => (Vec::new(), None),
    };
    // A role-scoped asserted_alias never becomes an edge: it would merge the
    // unit into the firm. It is kept apart and written scoped at commit.
    // Moved out in place: a partition would copy every record into a new list.
    let mut evidence = evidence;
    if !extra.is_empty() {
        let mut ids = evidence
            .iter()
            .map(|r| r.evidence_id.clone())
            .collect::<BTreeSet<_>>();
        evidence.extend(
            extra
                .into_iter()
                .filter(|r| ids.insert(r.evidence_id.clone())),
        );
    }
    let scoped_alias_records = evidence
        .extract_if(.., |record| scoped_alias_role(record).is_some())
        .collect::<Vec<_>>();
    let relationship_evidence = if relationship_profile.is_some() {
        evidence
            .iter()
            .filter(|record| record.operator.operator_id == "related")
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    if manifest.registries.is_empty() {
        return Err(solve_refusal(
            "The session manifest has no registry binding",
            json!({"field": "registries", "writes_performed": false}),
            "Reinitialize the session with --registry, then rerun canon session solve",
        ));
    };
    let mut registry_metadata_parts = Vec::new();
    let mut incumbents = BTreeMap::new();
    let mut incumbent_keys = BTreeMap::new();
    let mut incumbent_pairs = key_conflict::IncumbentPairs::default();
    let mut endpoints = BTreeMap::new();
    let mut related_pairs = BTreeSet::new();
    let mut role_incumbents = Vec::new();
    let mut stripped_names = StrippedNames::new();
    let mut registry_cannot_link_facts = Vec::new();
    let mut registry_pending_clusters = Vec::new();
    let mut held_keys = settle::HeldKeys::new();
    // Values an earlier session's review left ambiguous.
    let mut ambiguities = settle::Ambiguities::new();
    let mut identity_policies = BTreeMap::new();
    for registry_binding in &manifest.registries {
        if let Some(policy) =
            registry::constraints::SolverPolicy::load(Path::new(&registry_binding.path))?
        {
            identity_policies.insert(registry_binding.kind.clone(), policy);
        }
        let scoped_observations = observations
            .iter()
            .filter(|observation| observation.entity_type == registry_binding.kind)
            .cloned()
            .collect::<Vec<_>>();
        let registry_info = load_registry_info(
            Path::new(&registry_binding.path),
            &scoped_observations,
            &evidence,
            &registry_binding.kind,
            &rules,
        )?;
        incumbent_pairs.load(
            Path::new(&registry_binding.path),
            &registry_binding.kind,
            &registry_info.incumbent_keys,
            &rules,
        )?;
        stripped_names.extend(registry_info.stripped_names);
        registry_metadata_parts.push((registry_binding.kind.clone(), registry_info.metadata));
        incumbents.extend(registry_info.incumbents);
        incumbent_keys.extend(registry_info.incumbent_keys);
        endpoints.extend(registry_info.endpoints);
        role_incumbents.extend(registry_info.role_incumbents);
        held_keys.extend(
            registry_info
                .held_keys
                .into_iter()
                .map(|((namespace, value), id)| {
                    ((registry_binding.kind.clone(), namespace, value), id)
                }),
        );
        for fact in &registry_info.cannot_link_facts {
            for key in &fact.ambiguous_keys {
                let Some((namespace, value)) = key.split_once(':') else {
                    continue;
                };
                let held = ambiguities
                    .entry((
                        registry_binding.kind.clone(),
                        namespace.to_string(),
                        value.to_string(),
                    ))
                    .or_default();
                held.surfaces.extend(
                    [&fact.left_key, &fact.right_key]
                        .iter()
                        .filter_map(|key| key.strip_prefix("surface:"))
                        .map(str::to_string),
                );
                held.decided_by.extend(fact.decided_by.iter().cloned());
            }
        }
        registry_cannot_link_facts.extend(registry_info.cannot_link_facts);
        registry_pending_clusters.extend(registry_info.pending_clusters);
        related_pairs.extend(read_related_registry_pairs(
            Path::new(&registry_binding.path),
            &rules.role_relations,
        )?);
    }
    let registry_metadata = aggregate_registry_metadata(&registry_metadata_parts);
    // An observation whose role-scoped entry names a different id than the
    // unscoped one is its own node: the same spelling is a different entity in
    // that role.
    let observations = observations
        .into_iter()
        .map(|mut observation| {
            if let Some(role) = observation.role.clone()
                && let Some((_, _, canonical_id)) = role_incumbents
                    .iter()
                    .find(|(surface, r, _)| *surface == observation.surface && *r == role)
            {
                observation.node_key = format!("{}\u{0}role={role}", observation.node_key);
                incumbents.insert(observation.node_key.clone(), canonical_id.clone());
            }
            observation
        })
        .collect::<Vec<_>>();
    // An ambiguous value is not identity evidence: it is taken off the rows
    // before anything can join, mint or be written by it.
    let mut observations = observations;
    let mut observed_ambiguous = BTreeSet::new();
    let mut observations_with_ambiguous_keys = BTreeSet::new();
    if !ambiguities.is_empty() {
        for observation in &mut observations {
            let entity_type = observation.entity_type.clone();
            observation.keys.retain(|namespace, value| {
                let key = (entity_type.clone(), namespace.clone(), value.clone());
                let ambiguous = ambiguities.contains_key(&key);
                if ambiguous {
                    observed_ambiguous.insert(key);
                    observations_with_ambiguous_keys.insert(observation.obs_id.clone());
                }
                !ambiguous
            });
        }
        ambiguities.retain(|key, _| observed_ambiguous.contains(key));
    }
    // standalone.split_shared_names: one spelling carried by rows with different
    // values of an authoritative single-valued key is one node per value. The
    // keys decide; nothing is inferred from the name. Rows without the key stay
    // on the plain node.
    let mut shared_name_facts: Vec<(String, String, String, BTreeSet<String>)> = Vec::new();
    if rules.split_shared_names {
        let namespaces = rules
            .key_rules
            .iter()
            .filter(|(_, rule)| rule.authoritative && rule.single_valued)
            .map(|(namespace, _)| namespace.clone())
            .collect::<Vec<_>>();
        for namespace in namespaces {
            let mut values = BTreeMap::<(String, String), BTreeSet<String>>::new();
            for observation in &observations {
                if let Some(value) = observation.keys.get(&namespace) {
                    values
                        .entry((observation.entity_type.clone(), observation.surface.clone()))
                        .or_default()
                        .insert(value.clone());
                }
            }
            for ((entity_type, surface), distinct) in values {
                if distinct.len() < 2 {
                    continue;
                }
                for observation in observations
                    .iter_mut()
                    .filter(|o| o.entity_type == entity_type && o.surface == surface)
                {
                    let Some(value) = observation.keys.get(&namespace).cloned() else {
                        continue;
                    };
                    let base_key = observation.node_key.clone();
                    observation.node_key = format!("{base_key}\u{0}shared:{namespace}={value}");
                    // A name the registry already holds keeps its id only for
                    // the row whose key is that id's key.
                    if let Some(canonical_id) = incumbents.get(&base_key).cloned()
                        && incumbent_keys
                            .get(&format!("{}\u{0}{canonical_id}", observation.entity_type))
                            .and_then(|keys| keys.get(&namespace))
                            .is_some_and(|held| held.contains(&value))
                    {
                        incumbents.insert(observation.node_key.clone(), canonical_id);
                    }
                }
                shared_name_facts.push((surface, entity_type, namespace.clone(), distinct));
            }
        }
    }
    let (mut nodes, observations_by_id) =
        build_nodes(observations, incumbents, incumbent_keys, endpoints.clone());
    let key_checks = key_conflict::Checks {
        rules: &rules,
        observations: &observations_by_id,
        incumbents: &incumbent_pairs,
    };
    let mut key_pairings = BTreeMap::new();
    let mut derived_evidence = Vec::new();
    let mut edge_facts = BTreeMap::new();
    let mut same_node_distinct = BTreeSet::new();
    let mut reviews = settle::Reviews::default();

    derive_same_key_edges(
        &observations_by_id,
        &rules,
        &mut edge_facts,
        &mut derived_evidence,
    )?;
    derive_registry_key_edges(
        &observations_by_id,
        &endpoints,
        &rules,
        &mut edge_facts,
        &mut derived_evidence,
    )?;

    let mut registry_cannot_link_pairs = BTreeSet::new();
    let memory_key_index = if registry_cannot_link_facts.is_empty() {
        MemoryKeyIndex::default()
    } else {
        MemoryKeyIndex::new(&nodes, &endpoints)
    };
    for fact in &registry_cannot_link_facts {
        let left_nodes = memory_key_index.resolve(&fact.left_key, &endpoints);
        let right_nodes = memory_key_index.resolve(&fact.right_key, &endpoints);
        for left in left_nodes {
            for &right in &right_nodes {
                if left != right {
                    let pair = ordered_pair(left, right);
                    registry_cannot_link_pairs.insert(pair.clone());
                    let facts = edge_facts.entry(pair.clone()).or_insert_with(|| EdgeFacts {
                        left: pair.0.clone(),
                        right: pair.1.clone(),
                        ..EdgeFacts::default()
                    });
                    facts.evidence_types.insert("distinct".to_string());
                    facts.hits.push(EdgeEvidenceHit::new(
                        ScoreLane::AntiMerge,
                        "registry",
                        "distinct",
                        "registry_cannot_link",
                        ScoreUnits::ZERO,
                        true,
                        format!(
                            "registry cannot-link {} vs {} ({})",
                            fact.left_key, fact.right_key, fact.reason
                        ),
                    ));
                }
            }
        }
    }
    drop(memory_key_index);

    let unit_evidence = evidence
        .iter()
        .map(|record| (record.evidence_id.clone(), unit_evidence_info(record)))
        .collect::<BTreeMap<_, _>>();
    let adjudicated_distinct_pairs = evidence
        .iter()
        .filter(|record| is_distinct_adjudication(record))
        .filter_map(|record| {
            let (left, right) = pair_target(record)?;
            let left = resolve_target(left, &observations_by_id, &endpoints)?;
            let right = resolve_target(right, &observations_by_id, &endpoints)?;
            Some(ordered_pair(&left.node_key, &right.node_key))
        })
        .collect::<BTreeSet<_>>();
    let mut suppressed_trade_name_pairs = BTreeSet::new();
    let mut suppressed_relation_evidence_ids = BTreeSet::new();
    let mut dangling_evidence_count = 0;
    let mut discovery_edges = Vec::new();
    let mut grain_mismatches: Vec<SessionSolveContradiction> = Vec::new();
    for record in evidence {
        let Some((left_target_id, right_target_id)) = pair_target(&record) else {
            dangling_evidence_count += 1;
            continue;
        };
        let Some(left_target) = resolve_target(left_target_id, &observations_by_id, &endpoints)
        else {
            dangling_evidence_count += 1;
            continue;
        };
        let Some(right_target) = resolve_target(right_target_id, &observations_by_id, &endpoints)
        else {
            dangling_evidence_count += 1;
            continue;
        };
        let place_grains = place::is_place_grain(&left_target.entity_type)
            && place::is_place_grain(&right_target.entity_type);
        let party_grains = party::is_party_grain(&left_target.entity_type)
            && party::is_party_grain(&right_target.entity_type);
        let issuance = RELATION_TYPES.contains(&evidence_type(&record).as_str())
            && relation_value(&record) == "issued_by";
        if issuance {
            let subject = relation_subject_node(
                &record,
                left_target_id,
                right_target_id,
                &left_target.node_key,
                &right_target.node_key,
            );
            let (from, to) = if subject == left_target.node_key {
                (&left_target.entity_type, &right_target.entity_type)
            } else {
                (&right_target.entity_type, &left_target.entity_type)
            };
            if !crate::session::issuer_grains(from, to) {
                return Err(solve_refusal(
                    "issued_by requires an instrument subject and organization object".to_owned(),
                    json!({"reason":"invalid_issuer_grain","evidence_id":record.evidence_id,"writes_performed":false}),
                    "Check the subject and entity types before solving",
                ));
            }
        } else if left_target.entity_type != right_target.entity_type
            && (place_grains || party_grains)
        {
            // Two place grains never share a node, and neither do two party
            // grains, so nothing here can merge them. A relation along an
            // allowed (relation, subject grain, object grain) triple is the
            // only evidence that crosses grains. A veto between different
            // grains already agrees with the grains. Any other evidence
            // claims one identity across two grains: it is contradicted, not
            // applied, and not a refusal, so one misgrained row cannot block
            // the rest of the session.
            let crossing_type = evidence_type(&record);
            if crossing_type.is_empty() || DISTINCT_TYPES.contains(&crossing_type.as_str()) {
                continue;
            }
            let hierarchy = RELATION_TYPES.contains(&crossing_type.as_str()) && {
                let subject_node = relation_subject_node(
                    &record,
                    left_target_id,
                    right_target_id,
                    &left_target.node_key,
                    &right_target.node_key,
                );
                let (subject_grain, object_grain) = if subject_node == left_target.node_key {
                    (&left_target.entity_type, &right_target.entity_type)
                } else {
                    (&right_target.entity_type, &left_target.entity_type)
                };
                let relation = relation_value(&record);
                if place_grains {
                    place::hierarchy_allows(&relation, subject_grain, object_grain)
                } else {
                    party::relation_allows(&relation, subject_grain, object_grain)
                }
            };
            if !hierarchy {
                grain_mismatches.push(SessionSolveContradiction {
                    reason: place::GRAIN_MISMATCH_REASON.to_string(),
                    surfaces: ordered_unique_strings([
                        left_target.surface.clone(),
                        right_target.surface.clone(),
                    ]),
                    obs_ids: ordered_unique_strings([
                        left_target_id.to_string(),
                        right_target_id.to_string(),
                    ]),
                    evidence_ids: vec![record.evidence_id.clone()],
                });
                continue;
            }
        } else if left_target.entity_type != right_target.entity_type {
            return Err(solve_refusal(
                format!(
                    "Evidence {} crosses entity types {} and {}",
                    record.evidence_id, left_target.entity_type, right_target.entity_type
                ),
                json!({
                    "reason": CROSS_ENTITY_TYPE_EVIDENCE_REASON,
                    "evidence_id": record.evidence_id,
                    "left_target": left_target_id,
                    "left_entity_type": left_target.entity_type,
                    "right_target": right_target_id,
                    "right_entity_type": right_target.entity_type,
                    "writes_performed": false
                }),
                "Split observations by entity_type into separate sessions, then rerun canon session solve",
            ));
        }
        let left_node = left_target.node_key.clone();
        let right_node = right_target.node_key.clone();
        let mut evidence_type = evidence_type(&record);
        if evidence_type.is_empty() {
            continue;
        }
        // The two nodes belong to the same registry binding only within a
        // single kind. Compare resolved incumbents before adding an edge:
        // a derived relation would otherwise veto the existing identity.
        if evidence_type == "related"
            && left_target.entity_type == right_target.entity_type
            && is_name_structure_derivation(&record)
            && let Some(id) = nodes
                .get(&left_node)
                .and_then(|node| node.incumbent_canonical_id.as_ref())
            && nodes
                .get(&right_node)
                .and_then(|node| node.incumbent_canonical_id.as_ref())
                == Some(id)
        {
            suppressed_relation_evidence_ids.insert(record.evidence_id);
            continue;
        }
        if left_node == right_node {
            if evidence_type == "related" {
                return Err(Refusal {
                    code: RefusalCode::EBadRegistry,
                    message: "A directed relation names the same identity on both sides".into(),
                    detail: json!({"reason":"relation_self_loop","evidence_id":record.evidence_id,
                        "left":left_target_id,"right":right_target_id,"writes_performed":false}),
                    next_command: Some(
                        "Review the assertion and its endpoints before solving again".into(),
                    ),
                });
            }
            if DISTINCT_TYPES.contains(&evidence_type.as_str()) {
                same_node_distinct.insert(left_node.clone());
            }
            continue;
        }
        reviews.record(&record, &left_node, &right_node);
        let (left, right) = ordered_pair(&left_node, &right_node);
        let trade_name = matches!(evidence_type.as_str(), "asserted_alias" | "name_equivalent")
            && is_derived_trade_name(&record);
        if trade_name {
            if adjudicated_distinct_pairs.contains(&(left.clone(), right.clone())) {
                // Keep the assertion in the evidence stream, outside the merge graph.
                suppressed_trade_name_pairs.insert((left, right));
                continue;
            }
            // Sessions created before 0.27.2 recorded these as asserted aliases.
            evidence_type = "name_equivalent".to_string();
        }
        if matches!(evidence_type.as_str(), "name_similar" | "context_candidate") {
            discovery_edges.push((record.evidence_id.clone(), (left.clone(), right.clone())));
        }
        if evidence_type == "context_candidate" {
            continue;
        }
        let facts = edge_facts
            .entry((left.clone(), right.clone()))
            .or_insert_with(|| EdgeFacts {
                left,
                right,
                ..EdgeFacts::default()
            });
        facts.trade_name |= trade_name;
        facts.ordinary_name_equivalent |= !trade_name && evidence_type == "name_equivalent";
        facts.evidence_types.insert(evidence_type.clone());
        if is_positive_type(&evidence_type) {
            let mut endpoint_origins = left_target.origin_components.clone();
            merge_origin_components(
                &mut endpoint_origins,
                right_target.origin_components.clone(),
            );
            let eligible = rules.tier_b_types.contains(&evidence_type);
            let applies_to_surface = basis_string(&record, "applies_to") == Some("surface");
            // `basis.applies_to: surface` (derived evidence): the record names one
            // observation per surface, but the finding holds for the surface, so
            // every observation of both nodes counts toward origins.
            if applies_to_surface {
                for node_key in [&left_node, &right_node] {
                    let Some(node) = nodes.get(node_key) else {
                        continue;
                    };
                    for observation_id in &node.observation_ids {
                        if let Some(observation) = observations_by_id.get(observation_id) {
                            merge_origin_components(
                                &mut endpoint_origins,
                                observation.origin_components.clone(),
                            );
                        }
                    }
                }
            }
            let assertion_origins = record_origin_components(&record);
            if eligible {
                merge_origin_components(&mut facts.tier_b_origins, endpoint_origins.clone());
                merge_origin_components(&mut facts.tier_b_origins, assertion_origins.clone());
                facts.tier_b_evidence_ids.insert(record.evidence_id.clone());
            }
            facts.support.push(Support {
                evidence_id: record.evidence_id.clone(),
                kind: evidence_type.clone(),
                eligible,
                assertion_origins,
                endpoint_origins,
                applies_to_surface,
            });
        }
        facts.evidence_ids.insert(record.evidence_id.clone());
        facts.obs_ids.insert(left_target_id.to_string());
        facts.obs_ids.insert(right_target_id.to_string());
        facts.positive |= is_positive_type(&evidence_type);
        match if trade_name {
            IncumbentVariant::No
        } else {
            incumbent_variant(
                &record,
                &left_target,
                &right_target,
                &rules.incumbent_attach_steps,
            )
        } {
            IncumbentVariant::No => {}
            IncumbentVariant::Yes => facts.variant_of_incumbent = true,
            IncumbentVariant::BySuffix(committed) => {
                let form = normalize_name(&committed.surface, &rules.incumbent_attach_steps);
                let owner = nodes
                    .get(&committed.node_key)
                    .and_then(|node| node.incumbent_canonical_id.as_ref());
                let sole_owner = stripped_names
                    .get(&(committed.entity_type.clone(), form))
                    .is_some_and(|ids| ids.len() == 1 && owner.is_some_and(|id| ids.contains(id)));
                if sole_owner {
                    facts.variant_of_incumbent = true;
                } else {
                    facts.ambiguous_suffix_match = true;
                }
            }
        }
        if RELATION_TYPES.contains(&evidence_type.as_str()) {
            let relation = relation_value(&record);
            let subject = relation_subject_node(
                &record,
                left_target_id,
                right_target_id,
                &left_node,
                &right_node,
            );
            let period = relation_valid_time(&record)?.unwrap_or_default();
            facts
                .relation
                .entry((relation, subject, period))
                .or_default()
                .insert(record.evidence_id.clone());
        }
        facts.hits.push(hit_for_type(&evidence_type, &record));
    }

    let mut tiered_edges = BTreeMap::new();
    for (pair, facts) in &edge_facts {
        if let Some(tier) = tier_for(facts, &rules) {
            tiered_edges.insert(pair.clone(), tier);
        }
    }
    let mut graph_records = Vec::new();
    for (pair, facts) in &edge_facts {
        let joining = matches!(tiered_edges.get(pair), Some(EdgeTier::A | EdgeTier::B));
        // A human `different` decision can veto a pair that was still below
        // the acceptance threshold (for example, one `same_slot` observation
        // plus the imported `distinct` evidence). Keep that positive edge in
        // the signed graph so the anti-merge fact is evaluated inside its
        // existing evidence component instead of against two singleton nodes.
        // If an adjudication removed a trade-name match, remaining review
        // hints must qualify on their own to dispute it.
        let distinct_positive_edge =
            !suppressed_trade_name_pairs.contains(pair) && has_positive_distinct(facts);
        // A review-only incumbent comparison can expose a hard key conflict.
        // Retain only those negative cases so the disputed keyed row cannot
        // bypass the conflict by minting as a standalone observation.
        let disputed_incumbent_key = tiered_edges.get(pair) == Some(&EdgeTier::C)
            && nodes
                .get(&pair.0)
                .zip(nodes.get(&pair.1))
                .is_some_and(|(left, right)| {
                    left.incumbent_canonical_id.is_some() != right.incumbent_canonical_id.is_some()
                        && key_checks.conflict(&[left, right])
                });
        let hits = facts
            .hits
            .iter()
            .filter(|hit| {
                joining
                    || distinct_positive_edge
                    || disputed_incumbent_key
                    || DISTINCT_TYPES.contains(&hit.operator_id.as_str())
                    || RELATION_TYPES.contains(&hit.operator_id.as_str())
            })
            .cloned()
            .collect::<Vec<_>>();
        if !hits.is_empty() {
            graph_records.push(build_edge_evidence_record(
                facts.left.clone(),
                facts.right.clone(),
                hits,
            ));
        }
    }
    let graph_records = graph_records.into_iter().collect::<Result<Vec<_>, _>>()?;
    let incumbent_ids = nodes
        .iter()
        .filter_map(|(key, node)| {
            node.incumbent_canonical_id
                .as_ref()
                .map(|canonical_id| SurfaceIncumbentId {
                    surface_id: key.clone(),
                    canonical_id: canonical_id.clone(),
                })
        })
        .collect::<Vec<_>>();
    let mut graph = build_signed_evidence_graph(SignedEvidenceGraphInput {
        edge_records: graph_records,
        exact_bucket_assertions: Vec::new(),
        incumbent_ids,
    })?;
    graph.retained_surface_ids.extend(nodes.keys().cloned());
    let constraint_report = evaluate_signed_graph_components(&graph);
    let mut related_by_left = BTreeMap::<&str, Vec<&str>>::new();
    for facts in edge_facts
        .values()
        .filter(|facts| !facts.relation.is_empty())
    {
        related_by_left
            .entry(&facts.left)
            .or_default()
            .push(&facts.right);
    }

    let mut clusters = Vec::new();
    let mut contradictions = Vec::new();
    let max_cluster_surfaces = u64::try_from(rules.max_cluster_surfaces).map_err(|_| {
        solve_refusal(
            "The configured cluster size guard is too large for the solve budget",
            json!({
                "max_cluster_surfaces": rules.max_cluster_surfaces,
                "writes_performed": false
            }),
            "Lower guards.max_cluster_surfaces, then rerun canon session solve",
        )
    })?;
    let mut summary = SessionSolveSummary {
        node_count: nodes.len(),
        suppressed_same_incumbent_relations: suppressed_relation_evidence_ids.len(),
        ..SessionSolveSummary::default()
    };
    let relation_suppressed_nodes = edge_facts
        .values()
        .filter(|facts| facts.positive && tier_for(facts, &rules) == Some(EdgeTier::C))
        .filter(|facts| {
            nodes_are_related(
                nodes.get(&facts.left),
                nodes.get(&facts.right),
                &related_pairs,
            )
        })
        .flat_map(|facts| [facts.left.clone(), facts.right.clone()])
        .collect::<BTreeSet<_>>();
    // A component a review settles is evaluated as its sides.
    let mut components = Vec::new();
    // Node pairs a review put on different sides.
    let mut separated_pairs = BTreeSet::new();
    let mut split_nodes = BTreeSet::new();
    for component in constraint_report.components {
        let mut member_keys = component.surface_ids.clone();
        member_keys.sort();
        let violated = !component.hard_cannot_link_violations.is_empty();
        let settlement = (member_keys.len() <= rules.max_cluster_surfaces)
            .then(|| {
                settle::settle(
                    &member_keys,
                    &nodes,
                    &reviews,
                    &edge_facts,
                    &same_node_distinct,
                    |namespace| {
                        rules.is_authoritative_key(namespace)
                            || rules
                                .commit_key_namespaces
                                .iter()
                                .any(|committed| canonical_key_namespace(committed) == namespace)
                    },
                    &held_keys,
                )
            })
            .flatten();
        match settlement {
            Some(settle::Settlement::Split {
                sides,
                ambiguities: found,
            }) => {
                for (index, side) in sides.iter().enumerate() {
                    for other in &sides[index + 1..] {
                        for left in side {
                            for right in other {
                                separated_pairs.insert(ordered_pair(left, right));
                            }
                        }
                    }
                }
                for (key, facts) in found {
                    let held = ambiguities.entry(key).or_default();
                    held.surfaces.extend(facts.surfaces);
                    held.decided_by.extend(facts.decided_by);
                    held.evidence_ids.extend(facts.evidence_ids);
                }
                split_nodes.extend(member_keys);
                components.extend(sides.into_iter().map(|side| (side, false, None, true)));
            }
            Some(settle::Settlement::HeldByRegistry { shared_key }) => {
                let held = if shared_key {
                    "shared_key_in_registry"
                } else {
                    "registry_answers_both_sides"
                };
                // Reviewed apart and answered together: never one cluster's
                // acceptance.
                components.push((member_keys, true, Some(held), false));
            }
            None => components.push((member_keys, violated, None, false)),
        }
    }
    // Split nodes that lost a key value to the split.
    let mut stripped_nodes = BTreeSet::new();
    for node_key in &split_nodes {
        let Some(node) = nodes.get_mut(node_key) else {
            continue;
        };
        let entity_type = node_entity_type(node_key);
        for keys in [&mut node.keys, &mut node.observed_keys] {
            for (namespace, values) in keys.iter_mut() {
                let carried = values.len();
                values.retain(|value| {
                    !ambiguities.contains_key(&(
                        entity_type.clone(),
                        namespace.clone(),
                        value.clone(),
                    ))
                });
                if values.len() < carried {
                    stripped_nodes.insert(node_key.clone());
                }
            }
            keys.retain(|_, values| !values.is_empty());
        }
    }
    let mut component_by_node = BTreeMap::new();
    let mut discovery_components = Vec::new();
    let mut neighbor_bindings = BTreeMap::new();
    let extra_standalone = rules.mint_when_min_lineages.is_some()
        || !rules.allow_multi_valued_authoritative_keys.is_empty();
    let excluded = regex::RegexSet::new(&rules.exclude_surface_patterns).map_err(|error| {
        solve_refusal(
            "Unable to compile the standalone exclusion patterns",
            json!({"error": error.to_string(), "writes_performed": false}),
            "Correct standalone.exclude_surface_patterns in the rules and rerun solve",
        )
    })?;
    let mut disputed_nodes = BTreeSet::new();
    let mut pending_surfaces = BTreeSet::new();
    let mut contested_keys = BTreeMap::<(&str, &str, &str), Option<&str>>::new();
    if extra_standalone {
        disputed_nodes.extend(same_node_distinct.iter().map(String::as_str));
        for (_, (left, right)) in &discovery_edges {
            disputed_nodes.extend([left.as_str(), right.as_str()]);
        }
        for (left, right) in registry_cannot_link_pairs.iter().chain(&separated_pairs) {
            disputed_nodes.extend([left.as_str(), right.as_str()]);
        }
        for facts in edge_facts.values() {
            if tiered_edges.get(&(facts.left.clone(), facts.right.clone())) == Some(&EdgeTier::C)
                || !facts.relation.is_empty()
                || facts
                    .evidence_types
                    .iter()
                    .any(|kind| DISTINCT_TYPES.contains(&kind.as_str()))
            {
                disputed_nodes.extend([facts.left.as_str(), facts.right.as_str()]);
            }
        }
        pending_surfaces.extend(
            registry_pending_clusters
                .iter()
                .flat_map(|record| record.surfaces.iter().map(String::as_str)),
        );
        for observation in observations_by_id.values() {
            for (namespace, value) in &observation.keys {
                let owner = observation.node_key.as_str();
                let key = (
                    observation.entity_type.as_str(),
                    namespace.as_str(),
                    value.as_str(),
                );
                let entry = contested_keys.entry(key).or_insert(Some(owner));
                if *entry != Some(owner) {
                    *entry = None;
                }
            }
        }
    }
    for (member_keys, violated, held_by_registry, split) in components {
        let cluster_id = cluster_id(&member_keys);
        let member_nodes = member_keys
            .iter()
            .filter_map(|key| nodes.get(key))
            .collect::<Vec<_>>();
        // Sorted members let us walk their edge ranges in the map's order.
        let joining = member_keys
            .iter()
            .flat_map(|member| {
                tiered_edges
                    .range((member.clone(), String::new())..)
                    .take_while(move |((left, _), _)| left == member)
            })
            .filter(|((_, right), tier)| {
                matches!(tier, EdgeTier::A | EdgeTier::B)
                    && member_keys.binary_search(right).is_ok()
            })
            .collect::<Vec<_>>();
        let has_positive = !joining.is_empty();
        let all_tier_a = has_positive && joining.iter().all(|(_, tier)| **tier == EdgeTier::A);
        let key_conflict = key_checks.conflict(&member_nodes);
        let budget_decision = evaluate_solve_component_budget(
            SolveComponentBudgetInput::new(cluster_id.clone(), member_keys.clone()),
            SolveBudgetConfig::bounded_abstention(max_cluster_surfaces),
        )?;
        let oversized = budget_decision.action == SolveBudgetAction::Abstain;
        let incumbent_ids = member_nodes
            .iter()
            .filter_map(|node| node.incumbent_canonical_id.clone())
            .collect::<BTreeSet<_>>();
        let eligible_standalone = extra_standalone
            && member_nodes.len() == 1
            && !split
            && incumbent_ids.is_empty()
            && !disputed_nodes.contains(member_keys[0].as_str())
            && !pending_surfaces.contains(member_nodes[0].surface.as_str())
            && !member_nodes[0].surface.starts_with("registry:")
            && member_nodes[0]
                .observation_ids
                .is_disjoint(&observations_with_ambiguous_keys)
            && !excluded.is_match(&member_nodes[0].surface);
        let clean_keys = || {
            let entity_type = node_entity_type(&member_keys[0]);
            let node = member_nodes[0];
            node.observed_keys.iter().all(|(namespace, values)| {
                values.iter().all(|value| {
                    contested_keys.get(&(entity_type.as_str(), namespace.as_str(), value.as_str()))
                        == Some(&Some(member_keys[0].as_str()))
                        && !held_keys.contains_key(&(
                            entity_type.clone(),
                            namespace.clone(),
                            value.clone(),
                        ))
                        && !ambiguities.contains_key(&(
                            entity_type.clone(),
                            namespace.clone(),
                            value.clone(),
                        ))
                })
            })
        };
        let has_registry_endpoint = member_nodes
            .iter()
            .any(|node| node.observation_ids.is_empty());
        let relation_suppressed = member_keys
            .iter()
            .any(|key| relation_suppressed_nodes.contains(key));
        let mut conflict_reasons = Vec::new();
        let policy_conflict = identity_policies.get(&node_entity_type(&member_keys[0])).and_then(|policy| {
            let tier = if all_tier_a || !has_positive { "A" } else { "B" };
            let rows = member_nodes.iter().flat_map(|node| {
                    let surface = (!node.observation_ids.is_empty() && !node.surface.starts_with("registry:")).then(|| {
                    json!({"input":node.surface,"rule_id":format!("SESSION_TIER_{tier}")})
                });
                let keys = node.observed_keys.iter().flat_map(|(namespace, values)| {
                    values.iter().map(move |value| json!({"input":value,"rule_id":format!("SESSION_KEY_{}",namespace.to_ascii_uppercase())}))
                });
                surface.into_iter().chain(keys)
            });
            policy.conflict(&incumbent_ids, rows)
        });
        if let Some(reason) = &policy_conflict {
            conflict_reasons.push(reason.clone());
        }
        if incumbent_ids.len() > 1 {
            conflict_reasons.push("incumbent_conflict".to_string());
        }
        if key_conflict {
            conflict_reasons.push("key_conflict".to_string());
        }
        let registry_cannot_link = registry_cannot_link_pairs.iter().any(|pair| {
            member_keys.binary_search(&pair.0).is_ok() && member_keys.binary_search(&pair.1).is_ok()
        });
        if registry_cannot_link {
            conflict_reasons.push("registry_cannot_link".to_string());
        }
        let distinct_conflict = same_node_distinct
            .iter()
            .any(|key| member_keys.contains(key))
            || violated;
        if let Some(held) = held_by_registry {
            conflict_reasons.push(held.to_string());
        }
        // The contradiction reason stays `distinct`; the place veto kinds that
        // fired inside the component are named beside it.
        if distinct_conflict {
            let mut veto_kinds = edge_facts
                .values()
                .filter(|facts| {
                    member_keys.binary_search(&facts.left).is_ok()
                        && member_keys.binary_search(&facts.right).is_ok()
                })
                .flat_map(|facts| facts.evidence_types.iter())
                .filter(|kind| place::is_place_veto_type(kind))
                .cloned()
                .collect::<Vec<_>>();
            veto_kinds.sort();
            veto_kinds.dedup();
            conflict_reasons.extend(veto_kinds);
        }
        // A relation excludes identity across the whole component, including
        // when two positive edges connect its endpoints through another alias.
        let related_not_same = member_keys.iter().any(|left| {
            related_by_left.get(left.as_str()).is_some_and(|rights| {
                rights.iter().any(|right| {
                    member_keys
                        .binary_search_by(|key| key.as_str().cmp(right))
                        .is_ok()
                })
            })
        }) || (incumbent_ids.len() > 1
            && incumbent_ids.iter().any(|left| {
                related_pairs
                    .range((left.clone(), String::new())..)
                    .take_while(|(subject, _)| subject == left)
                    .any(|(_, right)| incumbent_ids.contains(right))
            }));
        if related_not_same {
            conflict_reasons.push("related_not_same".to_string());
        }
        let (outcome, tier, reason) = if oversized {
            (
                "oversized_cluster",
                None,
                format!(
                    "oversized_cluster:surfaces={} bridging_edges={}",
                    member_keys.len(),
                    joining.len()
                ),
            )
        } else if let Some(reason) = policy_conflict {
            ("contradiction", None, reason)
        } else if related_not_same {
            ("contradiction", None, "related_not_same".to_string())
        } else if registry_cannot_link {
            ("contradiction", None, "registry_cannot_link".to_string())
        } else if distinct_conflict {
            ("contradiction", None, "distinct".to_string())
        } else if incumbent_ids.len() > 1 {
            ("contradiction", None, "incumbent_conflict".to_string())
        } else if key_conflict {
            ("contradiction", None, "key_conflict".to_string())
        } else if has_positive {
            if all_tier_a {
                ("accepted", Some("A".to_string()), "tier_a".to_string())
            } else {
                ("accepted", Some("B".to_string()), "tier_b".to_string())
            }
        } else if (rules.mint_when_authoritative_key
            && member_nodes.len() == 1
            && exactly_one_authoritative_value(member_nodes[0], &rules))
            || (eligible_standalone
                && rules
                    .allow_multi_valued_authoritative_keys
                    .iter()
                    .any(|namespace| {
                        member_nodes[0]
                            .observed_keys
                            .get(namespace)
                            .is_some_and(|values| !values.is_empty())
                    })
                && clean_keys())
        {
            (
                "accepted",
                Some("A".to_string()),
                "single_keyed".to_string(),
            )
        } else if eligible_standalone
            && rules.mint_when_min_lineages.is_some_and(|minimum| {
                let mut origins = BTreeSet::new();
                merge_origin_components(
                    &mut origins,
                    member_nodes[0]
                        .observation_ids
                        .iter()
                        .filter_map(|id| observations_by_id.get(id))
                        .flat_map(|observation| observation.origin_components.iter().cloned())
                        .collect(),
                );
                origins.len() >= minimum
            })
            && clean_keys()
        {
            (
                "accepted",
                Some("POLICY".to_string()),
                "standalone_lineage_policy".to_string(),
            )
        } else if incumbent_ids.len() == 1
            && member_nodes.iter().any(|node| {
                rules.authoritative_keys.iter().any(|namespace| {
                    node.observed_keys
                        .get(namespace)
                        .is_some_and(|values| !values.is_empty())
                })
            })
        {
            // The row states the existing ID's name and an authoritative key
            // together: the ID gains the key with no new spelling needed.
            (
                "accepted",
                Some("A".to_string()),
                "incumbent_keyed".to_string(),
            )
        } else if incumbent_ids.len() == 1 {
            (
                "resolved_existing",
                None,
                "incumbent_without_positive_evidence".to_string(),
            )
        } else if split && member_keys.iter().any(|key| stripped_nodes.contains(key)) {
            // The only key this side had is the one it shares.
            ("standalone", None, "shared_key_ambiguous".to_string())
        } else if split {
            ("standalone", None, "reviewed_distinct".to_string())
        } else {
            ("standalone", None, "no_positive_evidence".to_string())
        };
        let surfaces = member_nodes
            .iter()
            .map(|node| node.surface.clone())
            .collect::<Vec<_>>();
        let observation_count = member_nodes
            .iter()
            .map(|node| node.observation_ids.len())
            .sum();
        let keys = collect_cluster_keys(&member_nodes);
        let incumbent_canonical_id = (incumbent_ids.len() == 1)
            .then(|| incumbent_ids.iter().next().cloned())
            .flatten();
        let accepting_evidence_ids = if outcome == "accepted" && has_positive {
            joining
                .iter()
                .flat_map(|entry| {
                    edge_facts
                        .get(entry.0)
                        .into_iter()
                        .flat_map(|facts| {
                            if *entry.1 == EdgeTier::B {
                                &facts.tier_b_evidence_ids
                            } else {
                                &facts.evidence_ids
                            }
                        })
                        .cloned()
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if outcome == "contradiction" {
            let mut evidence_ids = BTreeSet::new();
            let mut obs_ids = BTreeSet::new();
            for facts in edge_facts.values().filter(|facts| {
                member_keys.contains(&facts.left) && member_keys.contains(&facts.right)
            }) {
                evidence_ids.extend(facts.evidence_ids.iter().cloned());
                obs_ids.extend(facts.obs_ids.iter().cloned());
            }
            for node in &member_nodes {
                obs_ids.extend(node.observation_ids.iter().cloned());
            }
            contradictions.push(SessionSolveContradiction {
                reason: reason.clone(),
                surfaces: surfaces.clone(),
                obs_ids: obs_ids.into_iter().collect(),
                evidence_ids: evidence_ids.into_iter().collect(),
            });
            summary.contradiction += 1;
        } else if outcome == "accepted" {
            let pairs = key_checks.pairings(&member_nodes);
            if !pairs.is_empty() {
                key_pairings.insert(cluster_id.clone(), pairs);
            }
            let existing_attachment = has_registry_endpoint && incumbent_ids.len() == 1;
            if existing_attachment {
                summary.resolved_existing += 1;
            }
            if !(relation_suppressed && existing_attachment) {
                match tier.as_deref() {
                    Some("A") => summary.accepted_tier_a += 1,
                    Some("B") => summary.accepted_tier_b += 1,
                    Some("POLICY") => summary.accepted_standalone_policy += 1,
                    _ => {}
                }
            }
        } else if outcome == "resolved_existing" {
            summary.resolved_existing += 1;
        } else if outcome == "oversized_cluster" {
            summary.oversized_cluster += 1;
        } else {
            summary.standalone += 1;
        }
        if !discovery_edges.is_empty() || relationship_profile.is_some() {
            if relationship_profile.is_some()
                && outcome == "accepted"
                && matches!(tier.as_deref(), Some("A" | "B"))
                && !accepting_evidence_ids.is_empty()
            {
                let observation_ids = member_nodes
                    .iter()
                    .flat_map(|n| n.observation_ids.iter().cloned())
                    .collect::<Vec<_>>();
                let proof = super::session_relationships::GroundedBinding {
                    cluster: cluster_id.clone(),
                    evidence_ids: accepting_evidence_ids.clone(),
                    observation_ids,
                };
                for id in &proof.observation_ids {
                    neighbor_bindings.insert(id.clone(), proof.clone());
                }
            }
            let index = discovery_components.len();
            for key in member_keys {
                component_by_node.insert(key, index);
            }
            discovery_components.push((outcome, member_nodes));
        }
        clusters.push(SessionSolveCluster {
            cluster_id,
            outcome: outcome.to_string(),
            tier,
            surfaces,
            observation_count,
            keys,
            incumbent_canonical_id,
            accepting_evidence_ids,
            reason,
            conflict_reasons,
        });
    }

    let mut review = Vec::new();
    let mut suppressed_by_relation = 0;
    let mut suppressed_by_cannot_link = 0;
    let mut review_new = 0;
    let mut review_known = 0;
    let mut pending_index = None;
    for facts in edge_facts
        .values()
        .filter(|facts| facts.positive && tier_for(facts, &rules) == Some(EdgeTier::C))
    {
        if !facts.relation.is_empty()
            || nodes_are_related(
                nodes.get(&facts.left),
                nodes.get(&facts.right),
                &related_pairs,
            )
        {
            suppressed_by_relation += 1;
            continue;
        }
        let pending_match = pending_index
            .get_or_insert_with(|| PendingReviewIndex::new(&registry_pending_clusters))
            .for_pair(
                (&facts.left, &facts.right),
                nodes
                    .get(&facts.left)
                    .zip(nodes.get(&facts.right))
                    .map(|(left, right)| (left.surface.as_str(), right.surface.as_str())),
            )
            .map(str::to_owned);
        // A pair that carries a veto, from the registry or from `distinct`
        // evidence in this session, is reported once as a contradiction. It is
        // not also a review pair: more supporting evidence cannot settle it.
        if registry_cannot_link_pairs.contains(&(facts.left.clone(), facts.right.clone()))
            || separated_pairs.contains(&(facts.left.clone(), facts.right.clone()))
            || has_positive_distinct(facts)
        {
            suppressed_by_cannot_link += 1;
            continue;
        }
        let evidence_types = facts
            .evidence_types
            .iter()
            .filter(|kind| is_positive_type(kind))
            .cloned()
            .collect::<Vec<_>>();
        let mut requirements = EvidenceRequirements::for_edge(facts, &rules);
        requirements.support = facts.support.clone();
        requirements.origin_components = facts.tier_b_origins.clone();
        for (side, key) in [&facts.left, &facts.right].into_iter().enumerate() {
            if let Some(node) = nodes.get(key) {
                requirements.endpoints[side] = node.observation_ids.iter().cloned().collect();
                requirements.incumbents[side] = node.incumbent_canonical_id.clone();
            }
        }
        requirements
            .support
            .sort_by(|a, b| a.evidence_id.cmp(&b.evidence_id));
        if pending_match.is_some() {
            review_known += 1;
        } else {
            review_new += 1;
        }
        let escrow_id = Some(pending_match.clone().unwrap_or_else(|| {
            generated_pending_id(
                nodes
                    .get(&facts.left)
                    .map(|node| node.surface.as_str())
                    .unwrap_or(&facts.left),
                nodes
                    .get(&facts.right)
                    .map(|node| node.surface.as_str())
                    .unwrap_or(&facts.right),
            )
        }));
        review.push(SessionSolveReview {
            left_surface: nodes
                .get(&facts.left)
                .map(|node| node.surface.clone())
                .unwrap_or_default(),
            right_surface: nodes
                .get(&facts.right)
                .map(|node| node.surface.clone())
                .unwrap_or_default(),
            evidence_types,
            lineage_count: facts.tier_b_origins.len(),
            missing: requirements.missing().to_string(),
            requirements: Some(requirements),
            known_pending: pending_match.is_some(),
            escrow_id,
        });
    }
    review.sort_by(|left, right| {
        left.left_surface
            .cmp(&right.left_surface)
            .then_with(|| left.right_surface.cmp(&right.right_surface))
    });
    summary.review = review.len();
    summary.suppressed_by_relation = suppressed_by_relation;
    summary.suppressed_by_cannot_link = suppressed_by_cannot_link;
    summary.review_new = review_new;
    summary.review_known = review_known;

    let mut relations = edge_facts
        .values()
        .filter(|facts| !facts.relation.is_empty())
        .flat_map(|facts| {
            facts
                .relation
                .iter()
                .map(|((relation, subject, period), evidence)| {
                    let object = if subject == &facts.right {
                        &facts.left
                    } else {
                        &facts.right
                    };
                    SessionSolveRelation {
                        left_surface: nodes
                            .get(&facts.left)
                            .map(|node| node.surface.clone())
                            .unwrap_or_default(),
                        right_surface: nodes
                            .get(&facts.right)
                            .map(|node| node.surface.clone())
                            .unwrap_or_default(),
                        subject_surface: nodes
                            .get(subject)
                            .map(|node| node.surface.clone())
                            .unwrap_or_default(),
                        object_surface: nodes
                            .get(object)
                            .map(|node| node.surface.clone())
                            .unwrap_or_default(),
                        relation: relation.clone(),
                        evidence_ids: evidence.iter().cloned().collect(),
                        subject_entity_type: node_entity_type(subject),
                        object_entity_type: node_entity_type(object),
                        object_external_id: None,
                        valid_time: period.clone(),
                        declared_role: false,
                    }
                })
        })
        .collect::<Vec<_>>();
    relations.extend(role_relations);
    relations.sort_by(|left, right| {
        left.subject_surface
            .cmp(&right.subject_surface)
            .then_with(|| left.object_surface.cmp(&right.object_surface))
            .then_with(|| left.relation.cmp(&right.relation))
            .then_with(|| left.valid_time.cmp(&right.valid_time))
            .then_with(|| left.evidence_ids.cmp(&right.evidence_ids))
    });
    relations.dedup();
    summary.relations = relations.len();
    summary.dangling_evidence = dangling_evidence_count;
    summary.contradiction += grain_mismatches.len();
    contradictions.extend(grain_mismatches);
    summary.cluster_count = clusters.len();
    clusters.sort_by(|left, right| left.cluster_id.cmp(&right.cluster_id));
    derived_evidence.sort_by(|left, right| left.evidence_id.cmp(&right.evidence_id));
    contradictions.sort_by(|left, right| {
        left.reason
            .cmp(&right.reason)
            .then_with(|| left.surfaces.cmp(&right.surfaces))
    });
    let standalone_count = summary.standalone;

    // A role-scoped spelling is still a spelling: none is written across a
    // reviewed or remembered cannot-link.
    let scoped_aliases = build_scoped_aliases(
        &scoped_alias_records,
        &observations_by_id,
        |scoped, unit| {
            reviews.is_distinct(scoped, unit)
                || registry_cannot_link_pairs.contains(&ordered_pair(scoped, unit))
        },
    );
    let shared_names = shared_name_facts
        .into_iter()
        .map(
            |(surface, entity_type, namespace, values)| session::SessionSharedName {
                members: values
                    .into_iter()
                    .map(|value| session::SessionSharedNameMember {
                        cluster_id: clusters
                            .iter()
                            .find(|cluster| {
                                cluster.surfaces.contains(&surface)
                                    && cluster
                                        .keys
                                        .get(&namespace)
                                        .is_some_and(|held| held.contains(&value))
                            })
                            .map(|cluster| cluster.cluster_id.clone()),
                        canonical_id: None,
                        value,
                    })
                    .collect(),
                surface,
                entity_type,
                namespace,
            },
        )
        .collect::<Vec<_>>();
    let units = build_units(
        &relations,
        &clusters,
        &unit_evidence,
        &rules.authoritative_keys,
    );
    let mut artifact = SessionSolveArtifact {
        version: SESSION_SOLVE_VERSION.to_string(),
        inputs: SessionSolveInputs {
            observations_generation,
            evidence_generation,
            rules_hash,
            registry: registry_metadata,
        },
        authoritative_keys: rules.authoritative_keys.clone(),
        commit_key_namespaces: rules.commit_key_namespaces.clone(),
        summary,
        clusters,
        review,
        relations,
        suppressed_relation_evidence_ids,
        contradictions,
        standalone_count,
        dangling_evidence_count,
        derived_evidence,
        relationship_discovery: None,
        scoped_aliases,
        units,
        shared_names,
        ambiguous_keys: settle::ambiguous_key_rows(ambiguities),
        key_pairings,
    };
    let discovery_evidence_ids = if !discovery_edges.is_empty() || relationship_profile.is_some() {
        let component_pair = |left: &str, right: &str| {
            let left = *component_by_node.get(left)?;
            let right = *component_by_node.get(right)?;
            Some(if left < right {
                (left, right)
            } else {
                (right, left)
            })
        };
        let blocked: BTreeSet<_> = edge_facts
            .values()
            .filter(|facts| {
                !facts.relation.is_empty()
                    || facts
                        .evidence_types
                        .iter()
                        .any(|kind| DISTINCT_TYPES.contains(&kind.as_str()))
            })
            .filter_map(|facts| component_pair(&facts.left, &facts.right))
            .chain(
                separated_pairs
                    .iter()
                    .chain(&registry_cannot_link_pairs)
                    .filter_map(|(left, right)| component_pair(left, right)),
            )
            .collect();
        let eligible = |left: &str, right: &str| {
            let Some((a, b)) = component_pair(left, right) else {
                return false;
            };
            let (a_outcome, a_nodes) = &discovery_components[a];
            let (b_outcome, b_nodes) = &discovery_components[b];
            if a == b
                || blocked.contains(&(a, b))
                || [a_outcome, b_outcome]
                    .iter()
                    .any(|outcome| matches!(**outcome, "contradiction" | "oversized_cluster"))
                || [a_outcome, b_outcome]
                    .iter()
                    .all(|outcome| matches!(**outcome, "accepted" | "resolved_existing"))
                || tiered_edges.get(&ordered_pair(left, right)) == Some(&EdgeTier::C)
                || a_nodes.iter().any(|a| {
                    b_nodes
                        .iter()
                        .any(|b| nodes_are_related(Some(a), Some(b), &related_pairs))
                })
            {
                return false;
            }
            let members: Vec<_> = a_nodes.iter().chain(b_nodes).copied().collect();
            !key_checks.conflict(&members)
        };
        let mut ids = discovery_edges
            .into_iter()
            .filter_map(|(id, (left, right))| eligible(&left, &right).then_some(id))
            .collect::<Vec<_>>();
        if let Some((profile, snapshot)) = relationship_profile.zip(relationship_snapshot.as_ref())
        {
            let index = load_relationship_index(
                profile,
                snapshot,
                &manifest,
                &artifact,
                &relationship_evidence,
                neighbor_bindings,
            )?;
            let (records, diagnostics) = index.discover(
                |observation_id| {
                    observations_by_id
                        .get(observation_id)
                        .map(|row| row.node_key.as_str())
                },
                eligible,
            )?;
            ids.extend(records.iter().map(|record| record.evidence_id.clone()));
            artifact.derived_evidence.extend(records);
            artifact
                .derived_evidence
                .sort_by(|a, b| a.evidence_id.cmp(&b.evidence_id));
            artifact.relationship_discovery = Some(diagnostics);
        }
        ids.sort();
        Some(ids)
    } else {
        None
    };
    Ok(ComputedSolve {
        artifact,
        discovery_evidence_ids,
    })
}

fn solve_policy_fingerprint() -> String {
    hash_bytes(b"canon.entity.session.solve.v1:eligible-tier-b-origins:component-relations")
}

pub(crate) fn retained_policy_matches(
    snapshot: &EntityPublicationSnapshot,
    artifact: &SessionSolveArtifact,
) -> bool {
    let path = "solve/rules.yaml";
    snapshot.manifest.request_fingerprint == solve_policy_fingerprint()
        && snapshot
            .read_logical_file(path)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| rules::parse_rules_text(Path::new(path), text).ok())
            .is_some_and(|(_, hash)| hash == artifact.inputs.rules_hash)
}

fn publish_solve(
    session: &Path,
    computed: ComputedSolve,
    rules_path: &Path,
) -> Result<SessionSolveOutput, Refusal> {
    let ComputedSolve {
        artifact,
        discovery_evidence_ids,
    } = computed;
    let bytes = serde_json::to_vec(&artifact).map_err(|error| {
        solve_refusal(
            format!("Failed to serialize session solve artifact: {error}"),
            json!({"writes_performed": false}),
            "Rerun canon session solve after repairing the session inputs",
        )
    })?;
    let mut upstream_artifacts = vec![EntityPublicationUpstreamRef {
        version: SESSION_OBSERVATIONS_STREAM_ID.to_string(),
        content_hash: artifact.inputs.observations_generation.clone(),
    }];
    if let Some(generation_id) = &artifact.inputs.evidence_generation {
        upstream_artifacts.push(EntityPublicationUpstreamRef {
            version: SESSION_EVIDENCE_STREAM_ID.to_string(),
            content_hash: generation_id.clone(),
        });
    }
    let previous = open_optional_stream(session, SESSION_SOLVE_STREAM_ID)?;
    let omit_discovery = discovery_evidence_ids.is_none()
        && previous.as_ref().is_some_and(|snapshot| {
            snapshot
                .read_logical_file(DISCOVERY_ELIGIBILITY_PATH)
                .is_some()
        });
    let request = EntityPublicationRequest {
        stream_id: SESSION_SOLVE_STREAM_ID.to_string(),
        supersedes_generation_id: previous.map(|snapshot| snapshot.generation_id),
        request_fingerprint: solve_policy_fingerprint(),
        cache_mode: "disabled".to_string(),
        cache_status: "cold_start".to_string(),
        cache_receipt_hash: hash_bytes(b"canon.entity.session.solve.receipt.v1"),
        stage_order: vec![SESSION_PUBLICATION_STAGE.to_string()],
        upstream_artifacts,
        files: {
            let mut files = vec![EntityPublicationFileInput::new(
                "solve/solve.json",
                SESSION_PUBLICATION_STAGE,
                SESSION_SOLVE_VERSION,
                bytes,
            )];
            if let Some(ids) = &discovery_evidence_ids {
                files.push(EntityPublicationFileInput::new(
                    DISCOVERY_ELIGIBILITY_PATH,
                    SESSION_PUBLICATION_STAGE,
                    SESSION_SOLVE_VERSION,
                    serde_json::to_vec(ids).expect("discovery evidence IDs serialize"),
                ));
            }
            // The rule table text the solve ran under, so an evidence closure
            // can carry the text whose hash is `rules_hash`.
            if let Ok(rules_text) = fs::read(rules_path) {
                files.push(EntityPublicationFileInput::new(
                    "solve/rules.yaml",
                    SESSION_PUBLICATION_STAGE,
                    SESSION_SOLVE_VERSION,
                    rules_text,
                ));
            }
            files
        },
        omit_logical_paths: if omit_discovery {
            vec![DISCOVERY_ELIGIBILITY_PATH.to_string()]
        } else {
            Vec::new()
        },
    };
    let receipt = publish_stream_patch(session, request).map_err(|error| {
        solve_refusal(
            format!("Unable to publish session solve: {error}"),
            json!({"stream": SESSION_SOLVE_STREAM_ID, "writes_performed": error.writes_performed}),
            "Rerun the same canon session solve command",
        )
    })?;
    Ok(SessionSolveOutput {
        artifact,
        generation_id: receipt.generation_id,
        artifact_path: "solve/solve.json".to_string(),
    })
}

pub fn commit(
    request: EntitySessionCommitRequest,
) -> Result<session::SessionCommitOutput, Refusal> {
    let session = absolute_session_path(&request.session)?;
    let manifest = read_manifest(&session)?;
    if manifest.registries.is_empty() {
        return Err(solve_refusal(
            "The session manifest has no registry binding",
            json!({"field": "registries", "writes_performed": false}),
            "Reinitialize the session with --registry, then rerun canon session commit",
        ));
    }
    let solve_snapshot = open_required_stream(&session, SESSION_SOLVE_STREAM_ID, "solve")?;
    let solve_bytes = solve_snapshot
        .read_logical_file("solve/solve.json")
        .ok_or_else(|| {
            solve_refusal(
                "Session solve generation is missing solve/solve.json",
                json!({"stream": SESSION_SOLVE_STREAM_ID, "writes_performed": false}),
                "Run canon session solve, then rerun canon session commit",
            )
        })?;
    let solve_hash = hash_bytes(solve_bytes);
    let artifact =
        serde_json::from_slice::<SessionSolveArtifact>(solve_bytes).map_err(|error| {
            solve_refusal(
                format!("Session solve artifact is invalid: {error}"),
                json!({"stream": SESSION_SOLVE_STREAM_ID, "writes_performed": false}),
                "Run canon session solve, then rerun canon session commit",
            )
        })?;
    let observations_snapshot =
        open_required_stream(&session, SESSION_OBSERVATIONS_STREAM_ID, "observations")?;
    if artifact.inputs.observations_generation != observations_snapshot.generation_id {
        return Err(stale_solve_refusal(
            "observations_generation",
            &artifact.inputs.observations_generation,
            &observations_snapshot.generation_id,
        ));
    }
    let evidence_snapshot = open_optional_stream(&session, SESSION_EVIDENCE_STREAM_ID)?;
    let evidence_generation = evidence_snapshot
        .as_ref()
        .map(|snapshot| snapshot.generation_id.clone());
    if artifact.inputs.evidence_generation != evidence_generation {
        return Err(stale_solve_refusal(
            "evidence_generation",
            artifact
                .inputs
                .evidence_generation
                .as_deref()
                .unwrap_or("<none>"),
            evidence_generation.as_deref().unwrap_or("<none>"),
        ));
    }
    // Commit reads evidence only to write registry memory, so it keeps only the
    // records that can become memory and releases the shards.
    let memory_evidence = match evidence_snapshot {
        Some(snapshot) => read_evidence_as(&snapshot, |record| {
            is_memory_evidence(&record).then_some(record)
        })?
        .into_iter()
        .flatten()
        .collect(),
        None => Vec::new(),
    };
    let observation_values = read_observation_values(&observations_snapshot)?;
    drop(observations_snapshot);
    let mut current_metadata_parts = Vec::new();
    let mut current_registries = BTreeMap::new();
    for binding in &manifest.registries {
        let registry_path = Path::new(&binding.path);
        let loaded_registry = registry::load_registry(registry_path)
            .map_err(|error| Refusal::bad_registry(&binding.path, &error.to_string()))?;
        let registry_snapshot = registry_snapshot_hash(
            registry_path,
            &loaded_registry.meta.id,
            &loaded_registry.meta.version,
        )?;
        current_metadata_parts.push((
            binding.kind.clone(),
            SessionSolveRegistry {
                id: loaded_registry.meta.id.clone(),
                version: loaded_registry.meta.version.clone(),
                snapshot_hash: registry_snapshot.clone(),
                escrow_snapshot_hash: registry_escrow_snapshot_hash(registry_path)?,
            },
        ));
        current_registries.insert(binding.kind.clone(), (loaded_registry, registry_snapshot));
    }
    let current_metadata = aggregate_registry_metadata(&current_metadata_parts);
    let mut committed_registry_count = 0;
    for binding in &manifest.registries {
        let (loaded, _) = current_registries.get(&binding.kind).ok_or_else(|| {
            solve_refusal(
                format!("Registry state for kind '{}' is missing", binding.kind),
                json!({"kind": binding.kind, "writes_performed": false}),
                "Repair the session registry map, then rerun commit",
            )
        })?;
        if session::already_committed(&session, &solve_hash, &loaded.meta.id, &loaded.meta.version)?
            .is_some()
        {
            committed_registry_count += 1;
        }
    }
    let partial_commit = committed_registry_count > 0;
    if current_metadata != artifact.inputs.registry && !partial_commit {
        return Err(stale_solve_refusal(
            "registry",
            &format!(
                "{}@{}:{}",
                artifact.inputs.registry.id,
                artifact.inputs.registry.version,
                artifact.inputs.registry.snapshot_hash
            ),
            &format!(
                "{}@{}:{}",
                current_metadata.id, current_metadata.version, current_metadata.snapshot_hash
            ),
        ));
    }
    let needs_acceptance_recheck = |cluster: &SessionSolveCluster| {
        (matches!(cluster.outcome.as_str(), "accepted" | "resolved_existing")
            && cluster.surfaces.len() > 1)
            || cluster.tier.as_deref() == Some("B")
    };
    if committed_registry_count < manifest.registries.len()
        && artifact.clusters.iter().any(needs_acceptance_recheck)
        && solve_snapshot.manifest.request_fingerprint != solve_policy_fingerprint()
    {
        // Recheck old cross-surface decisions before commit. They may predate
        // the current origin eligibility and component-wide exclusion checks.
        let rules_path = Path::new("solve/rules.yaml");
        let rules_text = solve_snapshot
            .read_logical_file("solve/rules.yaml")
            .and_then(|bytes| std::str::from_utf8(bytes).ok());
        let (rules, rules_hash) = rules_text
            .map(|text| rules::parse_rules_text(rules_path, text))
            .transpose()?
            .ok_or_else(legacy_acceptance_refusal)?;
        if rules_hash != artifact.inputs.rules_hash {
            return Err(legacy_acceptance_refusal());
        }
        let checked = compute_solve(&session, rules, rules_hash, None, Vec::new())?.artifact;
        let checked_clusters = checked
            .clusters
            .iter()
            .map(|cluster| (&cluster.cluster_id, cluster))
            .collect::<BTreeMap<_, _>>();
        if checked.inputs != artifact.inputs
            || artifact
                .clusters
                .iter()
                .filter(|cluster| needs_acceptance_recheck(cluster))
                .any(|cluster| checked_clusters.get(&cluster.cluster_id) != Some(&cluster))
        {
            return Err(legacy_acceptance_refusal());
        }
    }
    let known_kinds = manifest
        .registries
        .iter()
        .map(|binding| binding.kind.as_str())
        .collect::<Vec<_>>();
    // --expect-base is checked for every kind before any kind writes. A kind
    // whose solve is already committed is an exact repeat, not a moved base.
    if let Some(raw) = request.expect_base.as_deref() {
        for binding in &manifest.registries {
            let expected =
                registries::flag_value_for_kind("--expect-base", raw, &binding.kind, &known_kinds)
                    .map_err(|error| {
                        solve_refusal(
                            format!("Invalid --expect-base: {error}"),
                            json!({"field": "expect-base", "writes_performed": false}),
                            "Use --expect-base kind=content_hash for each mapped entity kind",
                        )
                    })?;
            let Some(expected) = expected else {
                continue;
            };
            let Some((loaded_registry, _)) = current_registries.get(&binding.kind) else {
                continue;
            };
            if session::already_committed(
                &session,
                &solve_hash,
                &loaded_registry.meta.id,
                &loaded_registry.meta.version,
            )?
            .is_some()
            {
                continue;
            }
            let actual = registry::registry_identity(Path::new(&binding.path))?;
            if actual.content_hash != expected {
                return Err(Refusal {
                    code: RefusalCode::EEntityRegistrySnapshot,
                    message: format!(
                        "Registry directory for kind '{}' is not the base the driver synced",
                        binding.kind
                    ),
                    detail: json!({
                        "reason": "base_moved",
                        "kind": binding.kind,
                        "expected": expected,
                        "actual": actual.content_hash,
                        "writes_performed": false,
                    }),
                    next_command: Some(format!(
                        "Sync the registry directory again, or rerun with --expect-base {}",
                        actual.content_hash
                    )),
                });
            }
        }
    }
    let mut final_output = None;
    let kind_order = known_kinds.clone();
    // Ids an earlier kind's commit minted in this run. A relation between two
    // grains is written by the later kind and names the earlier kind's id.
    let mut committed_ids = BTreeMap::<String, String>::new();
    for binding in &manifest.registries {
        let (loaded_registry, registry_snapshot) =
            current_registries.get(&binding.kind).ok_or_else(|| {
                solve_refusal(
                    format!("Registry state for kind '{}' is missing", binding.kind),
                    json!({"kind": binding.kind, "writes_performed": false}),
                    "Repair the session registry map, then rerun commit",
                )
            })?;
        let expected_version =
            expected_registry_version(&artifact.inputs.registry.version, &binding.kind);
        let already = session::already_committed(
            &session,
            &solve_hash,
            &loaded_registry.meta.id,
            &loaded_registry.meta.version,
        )?;
        if let Some(already) = already {
            committed_ids.extend(
                already
                    .minted
                    .iter()
                    .map(|item| (item.cluster_id.clone(), item.canonical_id.clone())),
            );
            final_output = Some(merge_commit_outputs(final_output.take(), already));
            continue;
        }
        if !partial_commit
            && expected_version.as_deref() != Some(loaded_registry.meta.version.as_str())
        {
            return Err(stale_solve_refusal(
                "registry",
                &format!("{}@{}", binding.id, expected_version.unwrap_or_default()),
                &format!(
                    "{}@{}",
                    loaded_registry.meta.id, loaded_registry.meta.version
                ),
            ));
        }
        let plan = build_commit_plan(
            &artifact,
            CommitPlanContext {
                entity_kind: &binding.kind,
                alias_file: binding.alias_file.as_deref().unwrap_or("aliases.json"),
                key_file: binding.key_file.as_deref(),
                canonical_type: binding.canonical_type.as_deref().unwrap_or(&binding.kind),
                session_id: &manifest.session_id,
                solve_hash: &solve_hash,
                registry_version: &loaded_registry.meta.version,
                observation_values: &observation_values,
                kind_order: &kind_order,
                committed_ids: &committed_ids,
            },
        )?;
        let SessionCommitPlan {
            entries,
            skipped,
            relations,
        } = plan;
        if entries
            .iter()
            .any(|entry| entry.aliases.iter().any(|alias| alias.scope_role.is_some()))
            && !loaded_registry
                .scope_policy
                .optional_dimensions
                .iter()
                .any(|dimension| dimension == "role")
        {
            return Err(solve_refusal(
                "The session has role-scoped aliases but the registry has not opted in to an optional role scope",
                json!({
                    "reason": "scope_policy_missing",
                    "registry": binding.path,
                    "writes_performed": false
                }),
                "Run canon session solve after canon registry scope-policy --registry <DIR> --optional-dimension role --bump patch, then rerun commit",
            ));
        }
        let memory = build_registry_memory_write(
            &artifact,
            &memory_evidence,
            &observation_values,
            &binding.kind,
            Path::new(&binding.path),
            &loaded_registry.meta.id,
        )?;
        let next_version = match request.next_version.as_deref() {
            Some(raw) => {
                registries::flag_value_for_kind("--next-version", raw, &binding.kind, &known_kinds)
                    .map_err(|error| {
                        solve_refusal(
                            format!("Invalid --next-version: {error}"),
                            json!({"field": "next-version", "writes_performed": false}),
                            "Use --next-version kind=version for each mapped entity kind",
                        )
                    })?
            }
            None => None,
        };
        let output = session::commit(session::SessionCommitRequest {
            session: session.clone(),
            registry_kind: Some(binding.kind.clone()),
            solve_hash: solve_hash.clone(),
            observations_generation: artifact.inputs.observations_generation.clone(),
            evidence_generation: artifact.inputs.evidence_generation.clone(),
            registry: SessionCommitRegistryExpectation {
                id: loaded_registry.meta.id.clone(),
                version: loaded_registry.meta.version.clone(),
                snapshot_hash: registry_snapshot.clone(),
            },
            rules_hash: artifact.inputs.rules_hash.clone(),
            entries,
            skipped,
            relations,
            memory: Some(memory),
            next_version,
            bump: request.bump,
        })?;
        committed_ids.extend(
            output
                .minted
                .iter()
                .map(|item| (item.cluster_id.clone(), item.canonical_id.clone())),
        );
        final_output = Some(merge_commit_outputs(final_output.take(), output));
    }
    if let Some(output) = final_output.as_mut() {
        output.shared_names = commit_shared_names(&artifact, output);
        output.suppressed_same_incumbent_relations =
            artifact.summary.suppressed_same_incumbent_relations;
        if output.outcome == "nothing_to_commit"
            && output.suppressed_same_incumbent_relations > 0
            && artifact
                .clusters
                .iter()
                .all(|cluster| cluster.outcome == "resolved_existing")
        {
            // A fully resolved session needs no new registry version.
            output.outcome = "already_resolved".to_string();
        }
    }
    final_output.ok_or_else(|| {
        solve_refusal(
            "Session commit produced no registry result",
            json!({"writes_performed": false}),
            "Rerun canon session commit",
        )
    })
}

/// Combine the output of one kind's commit with what earlier kinds produced.
/// A kind with nothing to commit must not mask a kind that did commit; later
/// committed outputs already carry the receipt blocks of the earlier ones.
fn merge_commit_outputs(
    previous: Option<session::SessionCommitOutput>,
    next: session::SessionCommitOutput,
) -> session::SessionCommitOutput {
    match previous {
        Some(previous)
            if next.outcome == "nothing_to_commit" && previous.outcome != "nothing_to_commit" =>
        {
            previous
        }
        Some(mut previous)
            if next.outcome == "nothing_to_commit" && previous.outcome == "nothing_to_commit" =>
        {
            for registry in next.registries {
                if !previous
                    .registries
                    .iter()
                    .any(|item| item.id == registry.id)
                {
                    previous.registries.push(registry);
                }
            }
            previous
                .registries
                .sort_by(|left, right| left.id.cmp(&right.id));
            previous.skipped = next.skipped;
            previous
        }
        _ => next,
    }
}

fn expected_registry_version(version: &str, kind: &str) -> Option<String> {
    if !version.contains('=') {
        return Some(version.to_string());
    }
    version.split(',').find_map(|part| {
        let (candidate, value) = part.split_once('=')?;
        (candidate == kind).then(|| value.to_string())
    })
}

fn cluster_entity_kind(
    cluster: &SessionSolveCluster,
    observation_values: &BTreeMap<String, Vec<Value>>,
) -> Option<String> {
    let kinds = cluster
        .surfaces
        .iter()
        .flat_map(|surface| observation_values.get(surface).into_iter().flatten())
        .filter_map(|value| value.get("entity_type").and_then(Value::as_str))
        .collect::<BTreeSet<_>>();
    let mut matching = kinds
        .iter()
        .filter_map(|kind| {
            let mut member_keys = cluster
                .surfaces
                .iter()
                .map(|surface| format!("{kind}\u{0}{surface}"))
                .collect::<Vec<_>>();
            member_keys.sort();
            (cluster_id(&member_keys) == cluster.cluster_id).then(|| (*kind).to_string())
        })
        .collect::<Vec<_>>();
    if matching.len() == 1 {
        matching.pop()
    } else if kinds.len() == 1 {
        kinds.iter().next().map(|kind| (*kind).to_string())
    } else {
        None
    }
}

/// Whether an evidence record can become registry memory: a veto that names the
/// authority behind it.
fn is_memory_evidence(record: &crate::entity::evidence_ir::EvidenceRecord) -> bool {
    DISTINCT_TYPES.contains(&record.operator.operator_id.as_str())
        && record.authority_basis.is_some()
}

fn build_registry_memory_write(
    artifact: &SessionSolveArtifact,
    evidence: &[crate::entity::evidence_ir::EvidenceRecord],
    observation_values: &BTreeMap<String, Vec<Value>>,
    entity_kind: &str,
    registry_path: &Path,
    registry_id: &str,
) -> Result<SessionRegistryMemoryWrite, Refusal> {
    let mut cannot_link = BTreeMap::<(String, String), CannotLinkFact>::new();
    let mut pending = BTreeMap::<String, PendingClusterRecord>::new();
    let mut review_pending = BTreeSet::<String>::new();
    let mut settled_surfaces = Vec::new();
    let mut closures = Vec::new();
    let observations_by_id: BTreeMap<_, _> = observation_values
        .values()
        .flatten()
        .rev()
        .filter_map(|value| Some((value.get("obs_id")?.as_str()?, value)))
        .collect();
    let ambiguous = ambiguous_values(artifact, entity_kind);
    let owners = if evidence.iter().any(is_memory_evidence) {
        crate::registry::constraints::incumbent_owners(registry_path)?
    } else {
        BTreeMap::new()
    };
    let mut contested = BTreeSet::new();
    let reviewed_keys = evidence
        .iter()
        .any(|record| {
            record.authority_basis
                == Some(crate::entity::evidence_ir::EvidenceAuthorityBasis::ReviewedConstraint)
        })
        .then(|| ReviewedKeyOwners::new(artifact, observation_values, entity_kind));

    for record in evidence {
        if !is_memory_evidence(record) {
            continue;
        }
        let crate::entity::evidence_ir::EvidenceTarget::Pair { left_id, right_id } = &record.target
        else {
            continue;
        };
        if ![left_id, right_id].iter().all(|target| {
            observations_by_id
                .get(target.as_str())
                .and_then(|value| value.get("entity_type"))
                .and_then(Value::as_str)
                .is_none_or(|kind| kind == entity_kind)
        }) {
            continue;
        }
        // An ambiguous value cannot name either side of a cannot-link. Nor,
        // for a reviewed decision, can a value another cluster also carries:
        // a later session would match that cluster's rows to this side.
        let reviewed = record.authority_basis
            == Some(crate::entity::evidence_ir::EvidenceAuthorityBasis::ReviewedConstraint);
        let memory_key = |target: &str| {
            memory_key_for_target(target, observations_by_id.get(target).copied(), |key| {
                ambiguous.contains(key)
                    || (reviewed
                        && reviewed_keys.as_ref().is_some_and(|owners| {
                            let surface = observations_by_id
                                .get(target)
                                .and_then(|value| value.get("surface"))
                                .and_then(Value::as_str);
                            owners.has_other_cluster(key, surface)
                        }))
            })
        };
        let target_surfaces = || {
            [left_id, right_id]
                .iter()
                .filter_map(|target| {
                    observations_by_id
                        .get(target.as_str())?
                        .get("surface")?
                        .as_str()
                })
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let left_key = memory_key(left_id);
        let right_key = memory_key(right_id);
        let owner = |key: &str| {
            let ids = crate::registry::constraints::owners_for_key(&owners, key)?;
            ids.first().filter(|_| ids.len() == 1)
        };
        let surfaces = target_surfaces();
        let same_surface_owner = if let [left, right] = surfaces.as_slice() {
            let left = owner(&format!("surface:{left}"));
            left.is_some() && left == owner(&format!("surface:{right}"))
        } else {
            false
        };
        let left_owner = owner(&left_key);
        if same_surface_owner || left_owner.is_some() && left_owner == owner(&right_key) {
            // The solve still records the contradiction. Only a reviewed
            // registry correction can separate two incumbent spellings.
            contested.insert(record.evidence_id.as_str());
            continue;
        }
        if left_key == right_key {
            continue;
        }
        let (left_key, right_key) = ordered_pair(&left_key, &right_key);
        // A reviewed decision records the values it made ambiguous and who
        // decided, so later sessions keep them unused.
        let mut shared = Vec::new();
        let mut decided_by = Vec::new();
        if reviewed {
            let left_values = target_key_values(observations_by_id.get(left_id.as_str()).copied());
            let right_values =
                target_key_values(observations_by_id.get(right_id.as_str()).copied());
            shared = left_values
                .intersection(&right_values)
                .filter(|key| ambiguous.contains(*key))
                .cloned()
                .collect();
            // Also those other members of the two sides carry.
            let through_sides = artifact
                .ambiguous_keys
                .iter()
                .filter(|held| {
                    held.entity_type == entity_kind
                        && held.evidence_ids.contains(&record.evidence_id)
                })
                .map(|held| format!("{}:{}", held.namespace, held.value))
                .collect::<Vec<_>>();
            merge_sorted(&mut shared, &through_sides);
            if !shared.is_empty() {
                decided_by.push(settle::decided_by(record));
            }
        }
        if let Some(fact) = cannot_link.get_mut(&(left_key.clone(), right_key.clone())) {
            merge_sorted(&mut fact.ambiguous_keys, &shared);
            merge_sorted(&mut fact.decided_by, &decided_by);
        }
        if let std::collections::btree_map::Entry::Vacant(slot) =
            cannot_link.entry((left_key.clone(), right_key.clone()))
        {
            let observations = surfaces
                .iter()
                .flat_map(|surface| observation_values.get(surface).into_iter().flatten())
                .cloned()
                .collect::<Vec<_>>();
            let closure = crate::entity::session_provenance::build_outcome_closure(
                crate::entity::session_provenance::OutcomeClosureInput {
                    kind: "cannot_link",
                    subject: &format!("{left_key}|{right_key}"),
                    registry_id,
                    rules_hash: &artifact.inputs.rules_hash,
                    decision: json!({
                        "rule": record.operator.operator_id,
                        "reason": record.reason_code,
                    }),
                    observations,
                    evidence_ids: vec![record.evidence_id.clone()],
                },
            )
            .map_err(|error| {
                solve_refusal(
                    format!("Unable to build the evidence closure of a cannot-link fact: {error}"),
                    json!({"left_key": left_key, "right_key": right_key, "writes_performed": false}),
                    "Rerun canon session solve, then rerun commit",
                )
            })?;
            slot.insert(CannotLinkFact {
                left_key,
                right_key,
                reason: record.reason_code.clone(),
                outcome_ref: Some(closure.outcome_ref.clone()),
                closure_hash: Some(closure.closure_hash.clone()),
                ambiguous_keys: shared,
                decided_by,
            });
            closures.push(session::SessionCommitClosure {
                outcome_ref: closure.outcome_ref,
                closure_hash: closure.closure_hash,
                manifest: closure.manifest,
            });
        }
        settled_surfaces.push(surfaces);
    }

    let contradicted_surfaces = artifact
        .contradictions
        .iter()
        .flat_map(|contradiction| contradiction.surfaces.iter().cloned())
        .collect::<BTreeSet<_>>();
    for review in &artifact.review {
        if !surfaces_match_kind(
            [&review.left_surface, &review.right_surface],
            observation_values,
            entity_kind,
        ) {
            continue;
        }
        let escrow_id = review
            .escrow_id
            .clone()
            .unwrap_or_else(|| generated_pending_id(&review.left_surface, &review.right_surface));
        let surfaces =
            ordered_unique_strings([review.left_surface.clone(), review.right_surface.clone()]);
        let record = PendingClusterRecord {
            escrow_id: escrow_id.clone(),
            profile: "canon.entity.session".to_string(),
            doc_ids: observation_ids_for_surfaces(&surfaces, observation_values),
            surfaces: surfaces.clone(),
            anchors: anchors_for_surfaces(&surfaces, observation_values),
            witness_pairs: Vec::new(),
            state: "pending".to_string(),
        };
        // A pair inside a contradicted cluster is parked, but it is not a
        // review question of its own: the contradiction already says why.
        // Nor is a pair with a registry endpoint: the registry already holds
        // that side, so there is no unresolved question between two sessions'
        // worth of rows to remember.
        if !contradicted_surfaces.contains(&review.left_surface)
            && !contradicted_surfaces.contains(&review.right_surface)
            && observation_values.contains_key(&review.left_surface)
            && observation_values.contains_key(&review.right_surface)
        {
            review_pending.insert(escrow_id.clone());
        }
        pending.insert(escrow_id, record);
    }

    for contradiction in &artifact.contradictions {
        // Evidence that would merge two grains is an error in that evidence,
        // not an unresolved identity question: no escrow and no cleared
        // pending record.
        if contradiction.reason == place::GRAIN_MISMATCH_REASON {
            continue;
        }
        if contradiction.reason == "registry_cannot_link" || contradiction.reason == "distinct" {
            if contradiction
                .evidence_ids
                .iter()
                .any(|id| contested.contains(id.as_str()))
            {
                continue;
            }
            settled_surfaces.push(contradiction.surfaces.clone());
            continue;
        }
        if !surfaces_match_kind(
            contradiction.surfaces.iter().collect::<Vec<_>>(),
            observation_values,
            entity_kind,
        ) {
            continue;
        }
        let surfaces = ordered_unique_strings(contradiction.surfaces.clone());
        let escrow_id = generated_pending_id_for_many(&surfaces);
        pending.insert(
            escrow_id.clone(),
            PendingClusterRecord {
                escrow_id,
                profile: "canon.entity.session".to_string(),
                doc_ids: contradiction.obs_ids.clone(),
                surfaces: surfaces.clone(),
                anchors: anchors_for_surfaces(&surfaces, observation_values),
                witness_pairs: Vec::new(),
                state: "pending".to_string(),
            },
        );
    }

    for cluster in &artifact.clusters {
        if cluster.observation_count > 0
            && (cluster.is_accepted() || cluster.outcome == "resolved_existing")
        {
            settled_surfaces.push(cluster.surfaces.clone());
        }
    }
    // A pair a review split is decided: no parked question outlives it.
    for ambiguous in artifact
        .ambiguous_keys
        .iter()
        .filter(|ambiguous| ambiguous.entity_type == entity_kind)
    {
        settled_surfaces.push(ambiguous.surfaces.clone());
    }
    for relation in &artifact.relations {
        settled_surfaces.push(vec![
            relation.left_surface.clone(),
            relation.right_surface.clone(),
        ]);
    }
    let pending_clear = pending_ids_to_clear(registry_path, &settled_surfaces)?;

    Ok(SessionRegistryMemoryWrite {
        cannot_link: cannot_link.into_values().collect(),
        pending: pending.into_values().collect(),
        pending_clear,
        review_pending: review_pending.into_iter().collect(),
        closures,
    })
}

fn surfaces_match_kind<'a>(
    surfaces: impl IntoIterator<Item = &'a String>,
    observation_values: &BTreeMap<String, Vec<Value>>,
    entity_kind: &str,
) -> bool {
    surfaces.into_iter().all(|surface| {
        observation_values
            .get(surface.as_str())
            .into_iter()
            .flatten()
            .all(|value| value.get("entity_type").and_then(Value::as_str) == Some(entity_kind))
    })
}

fn memory_key_for_target(
    target: &str,
    observation: Option<&Value>,
    unusable: impl Fn(&str) -> bool,
) -> String {
    if target.starts_with("registry:") {
        return target.to_string();
    }
    let Some(value) = observation else {
        return target.to_string();
    };
    target_key_values(observation)
        .into_iter()
        .find(|key| !unusable(key))
        .unwrap_or_else(|| {
            format!(
                "surface:{}",
                value
                    .get("surface")
                    .and_then(Value::as_str)
                    .unwrap_or(target)
            )
        })
}

/// `namespace:value` of every key an observation carries.
fn target_key_values(observation: Option<&Value>) -> BTreeSet<String> {
    observation
        .and_then(|value| value.get("keys"))
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|object| object.iter())
        .filter_map(|(namespace, value)| {
            value
                .as_str()
                .and_then(|value| canonical_key_value(namespace, value))
                .map(|value| format!("{}:{value}", canonical_key_namespace(namespace)))
        })
        .collect()
}

struct ReviewedKeyOwners<'a> {
    clusters_by_surface: BTreeMap<&'a str, BTreeSet<usize>>,
    surfaces_by_key: BTreeMap<String, BTreeSet<&'a str>>,
}

impl<'a> ReviewedKeyOwners<'a> {
    fn new(
        artifact: &'a SessionSolveArtifact,
        observation_values: &'a BTreeMap<String, Vec<Value>>,
        entity_kind: &str,
    ) -> Self {
        let mut clusters_by_surface = BTreeMap::<_, BTreeSet<_>>::new();
        for (index, cluster) in artifact.clusters.iter().enumerate() {
            for surface in &cluster.surfaces {
                clusters_by_surface
                    .entry(surface.as_str())
                    .or_default()
                    .insert(index);
            }
        }
        let mut surfaces_by_key = BTreeMap::<_, BTreeSet<_>>::new();
        for (surface, observations) in observation_values {
            for observation in observations.iter().filter(|value| {
                value
                    .get("entity_type")
                    .and_then(Value::as_str)
                    .is_none_or(|kind| kind == entity_kind)
            }) {
                for key in target_key_values(Some(observation)) {
                    surfaces_by_key
                        .entry(key)
                        .or_default()
                        .insert(surface.as_str());
                }
            }
        }
        Self {
            clusters_by_surface,
            surfaces_by_key,
        }
    }

    fn has_other_cluster(&self, key: &str, surface: Option<&str>) -> bool {
        let Some(surface) = surface else { return false };
        self.surfaces_by_key.get(key).is_some_and(|owners| {
            owners.iter().any(|owner| {
                *owner != surface
                    && !self
                        .clusters_by_surface
                        .get(surface)
                        .zip(self.clusters_by_surface.get(owner))
                        .is_some_and(|(left, right)| !left.is_disjoint(right))
            })
        })
    }
}

/// `namespace:value` of the values ambiguous for one entity kind.
fn ambiguous_values(artifact: &SessionSolveArtifact, entity_kind: &str) -> BTreeSet<String> {
    artifact
        .ambiguous_keys
        .iter()
        .filter(|ambiguous| ambiguous.entity_type == entity_kind)
        .map(|ambiguous| format!("{}:{}", ambiguous.namespace, ambiguous.value))
        .collect()
}

fn merge_sorted(into: &mut Vec<String>, more: &[String]) {
    into.extend_from_slice(more);
    into.sort();
    into.dedup();
}

fn observation_ids_for_surfaces(
    surfaces: &[String],
    observation_values: &BTreeMap<String, Vec<Value>>,
) -> Vec<String> {
    let mut ids = surfaces
        .iter()
        .flat_map(|surface| observation_values.get(surface).into_iter().flatten())
        .filter_map(|value| {
            value
                .get("obs_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    ids
}

fn anchors_for_surfaces(
    surfaces: &[String],
    observation_values: &BTreeMap<String, Vec<Value>>,
) -> Vec<AnchorValue> {
    let mut anchors = surfaces
        .iter()
        .flat_map(|surface| observation_values.get(surface).into_iter().flatten())
        .flat_map(|value| {
            value
                .get("keys")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|object| object.iter())
                .filter_map(|(namespace, value)| {
                    value.as_str().map(|value| AnchorValue {
                        namespace: canonical_key_namespace(namespace),
                        value: canonical_key_value(namespace, value)
                            .unwrap_or_else(|| value.to_string()),
                    })
                })
        })
        .collect::<Vec<_>>();
    anchors.sort_by(|left, right| {
        left.namespace
            .cmp(&right.namespace)
            .then(left.value.cmp(&right.value))
    });
    anchors.dedup();
    anchors
}

fn ordered_unique_strings(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut values = values.into_iter().collect::<Vec<_>>();
    values.sort();
    values.dedup();
    values
}

fn generated_pending_id_for_many(surfaces: &[String]) -> String {
    let surfaces = ordered_unique_strings(surfaces.iter().cloned());
    let digest = blake3::hash(surfaces.join("\n").as_bytes())
        .to_hex()
        .to_string();
    format!("OE-{}", &digest[..12])
}

fn pending_ids_to_clear(
    registry_path: &Path,
    settled_surfaces: &[Vec<String>],
) -> Result<Vec<String>, Refusal> {
    if settled_surfaces.iter().all(Vec::is_empty) {
        return Ok(Vec::new());
    }
    let memory = crate::entity::runtime::incumbent::load_incumbent_memory(registry_path).map_err(
        |error| {
            solve_refusal(
                format!(
                    "Unable to load registry memory '{}': {error}",
                    registry_path.display()
                ),
                json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
                "Repair registry memory sidecars, then rerun canon session commit",
            )
        },
    )?;
    let mut postings = BTreeMap::<&str, Vec<usize>>::new();
    for (index, record) in memory.pending_clusters.iter().enumerate() {
        for surface in &record.surfaces {
            postings.entry(surface).or_default().push(index);
        }
    }
    let mut pending_clear = BTreeSet::new();
    for surfaces in settled_surfaces {
        let mut overlap = BTreeMap::<usize, usize>::new();
        for surface in surfaces.iter().collect::<BTreeSet<_>>() {
            for &index in postings.get(surface.as_str()).into_iter().flatten() {
                let count = overlap.entry(index).or_default();
                *count += 1;
                let record = &memory.pending_clusters[index];
                if *count == 2 || record.surfaces.len() == 1 {
                    pending_clear.insert(record.escrow_id.clone());
                }
            }
        }
    }
    Ok(pending_clear.into_iter().collect())
}

fn build_commit_plan(
    artifact: &SessionSolveArtifact,
    context: CommitPlanContext<'_>,
) -> Result<SessionCommitPlan, Refusal> {
    let mut clusters = artifact.clusters.clone();
    clusters.sort_by(|left, right| left.cluster_id.cmp(&right.cluster_id));
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    // Commit is where an ambiguous value is kept out of the registry: it is
    // written neither as a key alias nor as a spelling, so no exact lookup
    // answers it with either entity.
    let ambiguous = artifact
        .ambiguous_keys
        .iter()
        .filter(|ambiguous| ambiguous.entity_type == context.entity_kind)
        .collect::<Vec<_>>();
    let is_ambiguous = |namespace: Option<&str>, input: &str| {
        ambiguous.iter().any(|held| {
            namespace.is_none_or(|namespace| held.namespace == namespace) && held.value == input
        })
    };
    for cluster in clusters {
        if cluster_entity_kind(&cluster, context.observation_values)
            .is_some_and(|kind| kind != context.entity_kind)
        {
            continue;
        }
        if !cluster.is_accepted() {
            let cluster_id = cluster.cluster_id.clone();
            for reason in commit_skip_reasons(&cluster) {
                skipped.push(SessionCommitSkipped {
                    cluster_id: cluster_id.clone(),
                    reason,
                    detail: None,
                });
            }
            continue;
        }
        let tier = cluster.tier.clone().unwrap_or_default();
        // Registry anchors participate in solve even without observations.
        // Their identifiers and inherited keys are already in the registry.
        if cluster.observation_count == 0 && cluster.incumbent_canonical_id.is_some() {
            continue;
        }
        let mut surfaces = cluster.surfaces.clone();
        surfaces.sort();
        let mut aliases = Vec::new();
        let mut seen_inputs = BTreeSet::new();
        for surface in surfaces {
            if surface.starts_with("registry:") || is_ambiguous(None, &surface) {
                continue;
            }
            if cluster.incumbent_canonical_id.is_some()
                && !context.observation_values.contains_key(&surface)
            {
                continue;
            }
            if artifact.shared_names.iter().any(|shared| {
                shared.surface == surface && shared.entity_type == context.entity_kind
            }) {
                continue;
            }
            if seen_inputs.insert(surface.clone()) {
                aliases.push(SessionCommitAlias {
                    alias_file: context.alias_file.to_string(),
                    input: surface,
                    canonical_type: context.canonical_type.to_string(),
                    rule_id: format!("SESSION_TIER_{tier}"),
                    skip_if_existing: cluster.incumbent_canonical_id.is_some(),
                    session_authority: None,
                    closure: None,
                    scope_role: None,
                });
            }
        }
        let key_namespaces = artifact
            .authoritative_keys
            .iter()
            .chain(artifact.commit_key_namespaces.iter())
            .filter(|_| tier != "POLICY")
            .map(|namespace| canonical_key_namespace(namespace))
            .collect::<BTreeSet<_>>();
        for namespace in key_namespaces {
            let Some(values) = cluster.keys.get(&namespace) else {
                continue;
            };
            let mut values = values.clone();
            values.sort();
            for value in values {
                let invalid_value = value.clone();
                let value = canonical_key_value(&namespace, &value).ok_or_else(|| {
                    solve_refusal(
                        format!(
                            "Accepted cluster {} contains an invalid {} key",
                            cluster.cluster_id, namespace
                        ),
                        json!({
                            "cluster_id": cluster.cluster_id.clone(),
                            "namespace": namespace.clone(),
                            "value": invalid_value,
                            "writes_performed": false
                        }),
                        "Repair the session observation key, then rerun solve and commit",
                    )
                })?;
                if !is_ambiguous(Some(&namespace), &value) && seen_inputs.insert(value.clone()) {
                    aliases.push(SessionCommitAlias {
                        alias_file: context
                            .key_file
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("keys.{namespace}.json")),
                        input: value,
                        canonical_type: context.canonical_type.to_string(),
                        rule_id: format!("SESSION_KEY_{}", namespace.to_ascii_uppercase()),
                        skip_if_existing: true,
                        session_authority: None,
                        closure: None,
                        scope_role: None,
                    });
                }
            }
        }
        let cluster_observations = cluster
            .surfaces
            .iter()
            .flat_map(|surface| {
                context
                    .observation_values
                    .get(surface)
                    .into_iter()
                    .flatten()
            })
            .filter(|value| observation_belongs_to_cluster(value, &cluster, &artifact.shared_names))
            // One surface may be observed at two kinds (a building and the
            // address of the same name); a cluster owns only its own kind.
            .filter(|value| {
                value
                    .get("entity_type")
                    .and_then(Value::as_str)
                    .is_none_or(|kind| kind == context.entity_kind)
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut cluster_observations = cluster_observations;
        cluster_observations.sort_by(|left, right| {
            left.get("obs_id")
                .and_then(Value::as_str)
                .cmp(&right.get("obs_id").and_then(Value::as_str))
        });
        let provenance_context = crate::entity::session_provenance::ProvenanceContext {
            session_id: context.session_id,
            solve_hash: context.solve_hash,
            rules_hash: &artifact.inputs.rules_hash,
            registry_id: &artifact.inputs.registry.id,
            registry_version: context.registry_version,
            cluster: &cluster,
            canonical_id: cluster.incumbent_canonical_id.as_deref(),
            sensitivity: None,
        };
        let cluster_subject = crate::entity::session_provenance::outcome_subject(&cluster);
        let cluster_authority = crate::entity::session_provenance::build_authority_material_for_subject_with_observations(
            provenance_context,
            crate::entity::session_provenance::ProvenanceSubject {
                kind: if cluster.incumbent_canonical_id.is_some() {
                    "attached_alias"
                } else {
                    "minted_id"
                },
                subject: &cluster_subject,
                observation_values: &cluster_observations,
            },
        )
        .map_err(|error| {
            solve_refusal(
                format!(
                    "Unable to build evidence closure for accepted cluster {}: {error}",
                    cluster.cluster_id
                ),
                json!({"cluster_id": cluster.cluster_id, "writes_performed": false}),
                "Rerun canon session solve, then rerun commit",
            )
        })?;
        let mut entry_authority = None;
        for alias in &mut aliases {
            let (kind, subject) = if cluster.incumbent_canonical_id.is_some() {
                if let Some(namespace) = alias.rule_id.strip_prefix("SESSION_KEY_") {
                    (
                        "key_alias",
                        format!("{}:{}", namespace.to_ascii_lowercase(), alias.input),
                    )
                } else {
                    ("attached_alias", alias.input.clone())
                }
            } else {
                (
                    "minted_id",
                    crate::entity::session_provenance::outcome_subject(&cluster),
                )
            };
            let pairing = alias.rule_id.strip_prefix("SESSION_KEY_").and_then(|name| {
                artifact
                    .key_pairings
                    .get(&cluster.cluster_id)?
                    .get(&canonical_key_namespace(name))
            });
            let mut material = if kind == "minted_id" {
                cluster_authority.clone()
            } else {
                crate::entity::session_provenance::build_authority_material_for_subject_with_observations(
                    provenance_context,
                    crate::entity::session_provenance::ProvenanceSubject {
                        kind,
                        subject: &subject,
                        observation_values: if pairing.is_some() { &cluster_observations } else { &[] },
                    },
                )
                .map_err(|error| {
                    solve_refusal(
                        format!(
                            "Unable to build evidence closure for alias {} in cluster {}: {error}",
                            alias.input, cluster.cluster_id
                        ),
                        json!({"cluster_id": cluster.cluster_id, "input": alias.input, "writes_performed": false}),
                        "Rerun canon session solve, then rerun commit",
                    )
                })?
            };
            if let Some(pairing) = pairing {
                material.authority["shared_key"] = json!(pairing);
            }
            if entry_authority.is_none() {
                entry_authority = Some(material.clone());
            }
            alias.session_authority = Some(material.authority);
            alias.closure = Some(SessionCommitClosure {
                outcome_ref: material.closure.outcome_ref,
                closure_hash: material.closure.closure_hash,
                manifest: material.closure.manifest,
            });
        }
        let authority = entry_authority.unwrap_or(cluster_authority);
        entries.push(SessionCommitEntry {
            cluster_id: cluster.cluster_id.clone(),
            tier,
            outcome_ref: authority.closure.outcome_ref.clone(),
            closure_hash: authority.closure.closure_hash.clone(),
            canonical_id: cluster.incumbent_canonical_id.clone(),
            aliases,
            session_authority: Some(authority.authority),
            closure: Some(SessionCommitClosure {
                outcome_ref: authority.closure.outcome_ref,
                closure_hash: authority.closure.closure_hash,
                manifest: authority.closure.manifest,
            }),
        });
    }
    for scoped in artifact
        .scoped_aliases
        .iter()
        .filter(|scoped| scoped.entity_type == context.entity_kind)
    {
        let Some(cluster) = artifact.clusters.iter().find(|cluster| {
            cluster.surfaces.contains(&scoped.unit_surface)
                && ((cluster.is_accepted() && cluster.tier.as_deref() != Some("POLICY"))
                    || (cluster.outcome == "resolved_existing"
                        && cluster.incumbent_canonical_id.is_some()))
        }) else {
            skipped.push(SessionCommitSkipped {
                cluster_id: scoped.unit_surface.clone(),
                reason: "scoped_alias_unit_unresolved".to_string(),
                detail: Some(scoped.surface.clone()),
            });
            continue;
        };
        if is_ambiguous(None, &scoped.surface) {
            continue;
        }
        // A surface is never written scoped and unscoped to the same id.
        if cluster.surfaces.contains(&scoped.surface) {
            skipped.push(SessionCommitSkipped {
                cluster_id: cluster.cluster_id.clone(),
                reason: "scoped_alias_also_unscoped".to_string(),
                detail: Some(scoped.surface.clone()),
            });
            continue;
        }
        // The proof of a scoped alias is the cited asserted_alias (a tier A
        // type); an existing-id cluster carries no tier of its own.
        let mut proof_cluster = cluster.clone();
        if proof_cluster.tier.is_none() {
            proof_cluster.tier = Some("A".to_string());
        }
        let provenance_context = crate::entity::session_provenance::ProvenanceContext {
            session_id: context.session_id,
            solve_hash: context.solve_hash,
            rules_hash: &artifact.inputs.rules_hash,
            registry_id: &artifact.inputs.registry.id,
            registry_version: context.registry_version,
            cluster: &proof_cluster,
            canonical_id: cluster.incumbent_canonical_id.as_deref(),
            sensitivity: None,
        };
        let subject = format!("role={}:{}", scoped.role, scoped.surface);
        let material = crate::entity::session_provenance::build_authority_material_for_subject(
            provenance_context,
            crate::entity::session_provenance::ProvenanceSubject {
                kind: "attached_alias",
                subject: &subject,
                observation_values: &[],
            },
        )
        .map_err(|error| {
            solve_refusal(
                format!(
                    "Unable to build evidence closure for scoped alias {} of cluster {}: {error}",
                    scoped.surface, cluster.cluster_id
                ),
                json!({"cluster_id": cluster.cluster_id, "input": scoped.surface, "writes_performed": false}),
                "Rerun canon session solve, then rerun commit",
            )
        })?;
        let alias = SessionCommitAlias {
            alias_file: context.alias_file.to_string(),
            input: scoped.surface.clone(),
            canonical_type: context.canonical_type.to_string(),
            rule_id: "SESSION_SCOPED_ROLE".to_string(),
            skip_if_existing: true,
            session_authority: Some(material.authority.clone()),
            closure: Some(SessionCommitClosure {
                outcome_ref: material.closure.outcome_ref.clone(),
                closure_hash: material.closure.closure_hash.clone(),
                manifest: material.closure.manifest.clone(),
            }),
            scope_role: Some(scoped.role.clone()),
        };
        match entries
            .iter_mut()
            .find(|entry| entry.cluster_id == cluster.cluster_id)
        {
            Some(entry) => entry.aliases.push(alias),
            None => entries.push(SessionCommitEntry {
                cluster_id: cluster.cluster_id.clone(),
                tier: cluster
                    .tier
                    .clone()
                    .unwrap_or_else(|| "existing".to_string()),
                outcome_ref: material.closure.outcome_ref.clone(),
                closure_hash: material.closure.closure_hash.clone(),
                canonical_id: cluster.incumbent_canonical_id.clone(),
                aliases: vec![alias],
                session_authority: Some(material.authority),
                closure: Some(SessionCommitClosure {
                    outcome_ref: material.closure.outcome_ref,
                    closure_hash: material.closure.closure_hash,
                    manifest: material.closure.manifest,
                }),
            }),
        }
    }
    let relations = artifact
        .relations
        .iter()
        .filter(|relation| relation_belongs_to_kind(relation, &context))
        .filter_map(|relation| {
            let subject = commit_relation_endpoint(&artifact.clusters, relation, true, &context)?;
            let object = if let Some(external_id) = &relation.object_external_id {
                SessionCommitRelationEndpoint {
                    canonical_id: None,
                    cluster_id: None,
                    external_id: Some(external_id.clone()),
                    entity_type: relation.object_entity_type.clone(),
                }
            } else {
                commit_relation_endpoint(&artifact.clusters, relation, false, &context)?
            };
            Some(SessionCommitRelation {
                subject,
                declared_role: relation.declared_role,
                relation: relation.relation.clone(),
                object,
                valid_time: relation.valid_time.clone(),
                evidence_ids: relation.evidence_ids.clone(),
                observations: [
                    (&relation.subject_surface, &relation.subject_entity_type),
                    (&relation.object_surface, &relation.object_entity_type),
                ]
                .into_iter()
                .flat_map(|(surface, kind)| {
                    context
                        .observation_values
                        .get(surface)
                        .into_iter()
                        .flatten()
                        .filter(move |value| {
                            value
                                .get("entity_type")
                                .and_then(Value::as_str)
                                .is_none_or(|observed| observed == kind.as_str())
                        })
                })
                .cloned()
                .collect(),
            })
        })
        .collect();
    Ok(SessionCommitPlan {
        entries,
        skipped,
        relations,
    })
}

/// Which kind's commit writes a relation. A relation between two different
/// place grains is written by whichever of the two kinds commits later, so the
/// earlier kind's minted id is already known; every other relation is written
/// with its subject's kind.
fn relation_belongs_to_kind(
    relation: &SessionSolveRelation,
    context: &CommitPlanContext<'_>,
) -> bool {
    let subject_kind = relation.subject_entity_type.as_str();
    let object_kind = relation.object_entity_type.as_str();
    let cross_grain = relation.object_external_id.is_none()
        && subject_kind != object_kind
        && ((place::is_place_grain(subject_kind) && place::is_place_grain(object_kind))
            || (party::is_party_grain(subject_kind) && party::is_party_grain(object_kind))
            || relation.relation == "issued_by");
    if !cross_grain {
        return subject_kind == context.entity_kind;
    }
    let position = |kind: &str| {
        context
            .kind_order
            .iter()
            .position(|ordered| *ordered == kind)
    };
    match (position(subject_kind), position(object_kind)) {
        (Some(subject), Some(object)) => {
            context.entity_kind
                == if subject >= object {
                    subject_kind
                } else {
                    object_kind
                }
        }
        _ => subject_kind == context.entity_kind,
    }
}

fn commit_relation_endpoint(
    clusters: &[SessionSolveCluster],
    relation: &SessionSolveRelation,
    subject: bool,
    context: &CommitPlanContext<'_>,
) -> Option<SessionCommitRelationEndpoint> {
    let (surface, entity_type) = if subject {
        (&relation.subject_surface, &relation.subject_entity_type)
    } else {
        (&relation.object_surface, &relation.object_entity_type)
    };
    clusters
        .iter()
        .find(|cluster| {
            cluster
                .surfaces
                .iter()
                .any(|candidate| candidate == surface)
                // The same surface may be a cluster at two kinds.
                && cluster_entity_kind(cluster, context.observation_values)
                    .is_none_or(|kind| kind == *entity_type)
                && (cluster.is_accepted()
                    || (cluster.outcome == "resolved_existing"
                        && cluster.incumbent_canonical_id.is_some()))
        })
        .map(|cluster| {
            // A cluster an earlier kind minted in this run is already an id.
            let canonical_id = cluster
                .incumbent_canonical_id
                .clone()
                .or_else(|| context.committed_ids.get(&cluster.cluster_id).cloned());
            SessionCommitRelationEndpoint {
                cluster_id: canonical_id.is_none().then(|| cluster.cluster_id.clone()),
                canonical_id,
                external_id: None,
                entity_type: entity_type.clone(),
            }
        })
}

fn commit_skip_reasons(cluster: &SessionSolveCluster) -> Vec<String> {
    let mut reasons = Vec::new();
    if cluster.reason == "key_conflict" {
        reasons.push("key_conflict".to_string());
    } else if cluster.reason == "incumbent_conflict" {
        if cluster
            .conflict_reasons
            .iter()
            .any(|reason| reason == "key_conflict")
        {
            reasons.push("incumbent_conflict".to_string());
            reasons.push("key_conflict".to_string());
        } else {
            reasons.push("contradiction".to_string());
        }
    }
    if reasons.is_empty() {
        let reason = if cluster.incumbent_canonical_id.is_some() {
            "incumbent"
        } else if cluster.outcome == "contradiction" {
            "contradiction"
        } else if cluster.outcome == "standalone" {
            "standalone"
        } else if cluster.outcome == "review" || cluster.tier.is_none() {
            "review"
        } else {
            "not_accepted"
        };
        reasons.push(reason.to_string());
    }
    reasons
}

fn legacy_acceptance_refusal() -> Refusal {
    solve_refusal(
        "Saved acceptance decisions need to be recomputed under the current evidence and component constraints",
        json!({"reason": "stale_solve", "field": "acceptance_constraints", "writes_performed": false}),
        "Run canon session solve with the original rules, then rerun canon session commit",
    )
}

fn stale_solve_refusal(field: &str, expected: &str, actual: &str) -> Refusal {
    solve_refusal(
        format!("Session solve is stale for {field}"),
        json!({
            "reason": "stale_solve",
            "field": field,
            "expected": expected,
            "actual": actual,
            "writes_performed": false,
        }),
        "Run canon session solve, then rerun canon session commit",
    )
}

fn read_manifest(work_dir: &Path) -> Result<SessionManifest, Refusal> {
    let snapshot = open_required_stream(work_dir, SESSION_MANIFEST_STREAM_ID, "session manifest")?;
    let bytes = snapshot
        .read_logical_file("session/session.json")
        .ok_or_else(|| {
            solve_refusal(
                "Session manifest generation is missing session/session.json",
                json!({"stream": SESSION_MANIFEST_STREAM_ID, "writes_performed": false}),
                "Initialize the session again in a new work directory",
            )
        })?;
    serde_json::from_slice(bytes).map_err(|error| {
        solve_refusal(
            format!("Session manifest is invalid: {error}"),
            json!({"stream": SESSION_MANIFEST_STREAM_ID, "writes_performed": false}),
            "Initialize the session again in a new work directory",
        )
    })
}

fn open_required_stream(
    work_dir: &Path,
    stream_id: &str,
    label: &str,
) -> Result<EntityPublicationSnapshot, Refusal> {
    open_current_stream_generation(work_dir, stream_id).map_err(|error| {
        solve_refusal(
            format!("No committed {label} generation is available: {error}"),
            json!({"stream": stream_id, "writes_performed": false}),
            format!("Run the session {label} command, then rerun canon session solve"),
        )
    })
}

fn open_optional_stream(
    work_dir: &Path,
    stream_id: &str,
) -> Result<Option<EntityPublicationSnapshot>, Refusal> {
    match open_current_stream_generation(work_dir, stream_id) {
        Ok(snapshot) => Ok(Some(snapshot)),
        Err(error)
            if error.kind
                == crate::entity::publication::EntityPublicationErrorKind::UncommittedGeneration =>
        {
            Ok(None)
        }
        Err(error) => Err(solve_refusal(
            format!("Unable to read session stream {stream_id}: {error}"),
            json!({"stream": stream_id, "writes_performed": false}),
            "Repair the session publication, then rerun canon session solve",
        )),
    }
}

fn read_observation_values(
    snapshot: &EntityPublicationSnapshot,
) -> Result<BTreeMap<String, Vec<Value>>, Refusal> {
    let mut values = BTreeMap::<String, Vec<Value>>::new();
    for logical_path in snapshot
        .logical_paths()
        .filter(|path| path.starts_with("observations/") && path.ends_with(".jsonl"))
    {
        let bytes = snapshot.read_logical_file(logical_path).ok_or_else(|| {
            solve_refusal(
                format!("Observation shard {logical_path} is missing"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation stream, then rerun canon session commit",
            )
        })?;
        let text = std::str::from_utf8(bytes).map_err(|error| {
            solve_refusal(
                format!("Observation shard {logical_path} is not UTF-8: {error}"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation shard, then rerun canon session commit",
            )
        })?;
        for (line_number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let value = serde_json::from_str::<Value>(line).map_err(|error| {
                solve_refusal(
                    format!(
                        "Observation shard {logical_path} line {} is invalid: {error}",
                        line_number + 1
                    ),
                    json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "line": line_number + 1, "writes_performed": false}),
                    "Repair the observation stream, then rerun canon session commit",
                )
            })?;
            let Some(surface) = value.get("surface").and_then(Value::as_str) else {
                continue;
            };
            values.entry(surface.to_string()).or_default().push(value);
        }
    }
    for observations in values.values_mut() {
        observations.sort_by(|left, right| {
            left.get("obs_id")
                .and_then(Value::as_str)
                .cmp(&right.get("obs_id").and_then(Value::as_str))
        });
    }
    Ok(values)
}

fn read_observations(snapshot: &EntityPublicationSnapshot) -> Result<Vec<Observation>, Refusal> {
    let mut observations = BTreeMap::new();
    for logical_path in snapshot
        .logical_paths()
        .filter(|path| path.starts_with("observations/") && path.ends_with(".jsonl"))
    {
        let bytes = snapshot.read_logical_file(logical_path).ok_or_else(|| {
            solve_refusal(
                format!("Observation shard {logical_path} is missing"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation stream, then rerun canon session solve",
            )
        })?;
        let text = std::str::from_utf8(bytes).map_err(|error| {
            solve_refusal(
                format!("Observation shard {logical_path} is not UTF-8: {error}"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation shard, then rerun canon session solve",
            )
        })?;
        for (line_index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let raw = serde_json::from_str::<RawObservation>(line).map_err(|error| {
                solve_refusal(
                    format!(
                        "Observation shard {logical_path} line {} is invalid: {error}",
                        line_index + 1
                    ),
                    json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "line": line_index + 1, "writes_performed": false}),
                    "Repair the observation stream, then rerun canon session solve",
                )
            })?;
            let obs_id = ascii_trim(&raw.obs_id).to_string();
            let entity_type = ascii_trim(&raw.entity_type).to_string();
            let surface = ascii_trim(&raw.surface).to_string();
            if obs_id.is_empty() || entity_type.is_empty() || surface.is_empty() {
                return Err(solve_refusal(
                    format!(
                        "Observation shard {logical_path} line {} has an empty identity field",
                        line_index + 1
                    ),
                    json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "line": line_index + 1, "writes_performed": false}),
                    "Repair the observation identity fields, then rerun canon session solve",
                ));
            }
            let keys = raw
                .keys
                .into_iter()
                .filter_map(|(key, value)| value_to_key_value(&key, value))
                .filter_map(|(namespace, value)| {
                    canonical_key_value(&namespace, &value)
                        .map(|value| (canonical_key_namespace(&namespace), value))
                })
                .collect::<BTreeMap<_, _>>();
            let origin_components = observation_origins(&raw.source);
            let lineages = origin_components.iter().flatten().cloned().collect();
            let node_key = format!("{entity_type}\u{0}{surface}");
            let role = raw
                .context
                .get("role")
                .and_then(Value::as_str)
                .map(|role| ascii_trim(role).to_string())
                .filter(|role| !role.is_empty());
            let observation = Observation {
                obs_id: obs_id.clone(),
                entity_type,
                surface,
                node_key,
                keys,
                lineages,
                origin_components,
                role,
            };
            if observations.insert(obs_id.clone(), observation).is_some() {
                return Err(solve_refusal(
                    format!("Observation id {obs_id} occurs more than once in the session"),
                    json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "obs_id": obs_id, "writes_performed": false}),
                    "Use one canonical observation row per obs_id, then rerun solve",
                ));
            }
        }
    }
    Ok(observations.into_values().collect())
}

pub(super) fn observation_origins(source: &RawObservationSource) -> BTreeSet<BTreeSet<String>> {
    if let Some(ancestry) = &source.ancestry {
        if ancestry.status == "known" {
            let origins = ancestry
                .origin_source_ids
                .iter()
                .map(|origin| ascii_trim(origin).to_string())
                .filter(|origin| !origin.is_empty())
                .collect::<BTreeSet<_>>();
            if !origins.is_empty() {
                return BTreeSet::from([origins]);
            }
        }
        return BTreeSet::new();
    }
    source
        .lineage
        .as_deref()
        .map(ascii_trim)
        .filter(|value| !value.is_empty())
        .map(|lineage| BTreeSet::from([BTreeSet::from([lineage.to_string()])]))
        .unwrap_or_default()
}

fn read_evidence(
    snapshot: &EntityPublicationSnapshot,
) -> Result<Vec<crate::entity::evidence_ir::EvidenceRecord>, Refusal> {
    read_evidence_as(snapshot, |record| record)
}

/// Read, validate and deduplicate the session's evidence, keeping for each
/// record only what `keep` returns. One value per evidence id, in id order.
pub(crate) fn read_evidence_as<T>(
    snapshot: &EntityPublicationSnapshot,
    keep: impl Fn(crate::entity::evidence_ir::EvidenceRecord) -> T,
) -> Result<Vec<T>, Refusal> {
    // The digest of each record's canonical bytes settles whether two records
    // with one id are the same, without keeping the bytes.
    let mut records = BTreeMap::<String, (blake3::Hash, T)>::new();
    let mut canonical_bytes = Vec::new();
    for logical_path in snapshot
        .logical_paths()
        .filter(|path| path.starts_with("evidence/") && path.ends_with(".jsonl"))
    {
        let bytes = snapshot.read_logical_file(logical_path).ok_or_else(|| {
            solve_refusal(
                format!("Evidence shard {logical_path} is missing"),
                json!({"stream": SESSION_EVIDENCE_STREAM_ID, "writes_performed": false}),
                "Repair the evidence stream, then rerun canon session solve",
            )
        })?;
        let text = std::str::from_utf8(bytes).map_err(|error| {
            solve_refusal(
                format!("Evidence shard {logical_path} is not UTF-8: {error}"),
                json!({"stream": SESSION_EVIDENCE_STREAM_ID, "writes_performed": false}),
                "Repair the evidence shard, then rerun canon session solve",
            )
        })?;
        for (line_index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let record = serde_json::from_str::<crate::entity::evidence_ir::EvidenceRecord>(line)
                .map_err(|error| {
                    solve_refusal(
                        format!(
                            "Evidence shard {logical_path} line {} is invalid: {error}",
                            line_index + 1
                        ),
                        json!({"stream": SESSION_EVIDENCE_STREAM_ID, "line": line_index + 1, "writes_performed": false}),
                        "Repair the evidence stream, then rerun canon session solve",
                    )
                })?;
            let record = crate::entity::evidence_ir::canonicalize_record_with_buffer(
                record,
                &mut canonical_bytes,
            ).map_err(|error| {
                solve_refusal(
                    format!(
                        "Evidence shard {logical_path} line {} is not canonical: {error}",
                        line_index + 1
                    ),
                    json!({"stream": SESSION_EVIDENCE_STREAM_ID, "line": line_index + 1, "writes_performed": false}),
                    "Repair the evidence stream, then rerun canon session solve",
                )
            })?;
            let id = record.evidence_id.clone();
            canonical_bytes.clear();
            serde_json::to_writer(&mut canonical_bytes, &record).map_err(|error| {
                solve_refusal(
                    format!(
                        "Evidence shard {logical_path} line {} cannot be serialized: {error}",
                        line_index + 1
                    ),
                    json!({"stream": SESSION_EVIDENCE_STREAM_ID, "line": line_index + 1, "writes_performed": false}),
                    "Repair the evidence stream, then rerun canon session solve",
                )
            })?;
            let digest = blake3::hash(&canonical_bytes);
            if let Some((previous, _)) = records.insert(id.clone(), (digest, keep(record)))
                && previous != digest
            {
                return Err(solve_refusal(
                    format!("Evidence id {id} occurs with conflicting bytes"),
                    json!({"stream": SESSION_EVIDENCE_STREAM_ID, "evidence_id": id, "writes_performed": false}),
                    "Repair the evidence stream, then rerun canon session solve",
                ));
            }
        }
    }
    Ok(records.into_values().map(|(_, kept)| kept).collect())
}

struct RegistryInfo {
    metadata: SessionSolveRegistry,
    incumbents: BTreeMap<String, String>,
    incumbent_keys: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    endpoints: BTreeMap<String, RegistryEndpoint>,
    cannot_link_facts: Vec<CannotLinkFact>,
    pending_clusters: Vec<PendingClusterRecord>,
    /// (surface, role, canonical id) where the role-scoped entry answers
    /// differently from the unscoped one.
    role_incumbents: Vec<(String, String, String)>,
    /// Filled only when `strip_legal_suffix` is an attach step.
    stripped_names: StrippedNames,
    /// (namespace, value) of observed keys an exact lookup already answers,
    /// with the ID it answers.
    held_keys: BTreeMap<(String, String), String>,
}

/// (entity type, committed name after the attach steps) to the IDs holding it.
type StrippedNames = BTreeMap<(String, String), BTreeSet<String>>;

const STRIP_LEGAL_SUFFIX_STEP: &str = "strip_legal_suffix";

/// Index every committed name of one registry, not only those the session's
/// evidence cites: an attach by stripped name needs the form to have one owner.
fn load_stripped_names(
    connection: &Connection,
    registry_path: &Path,
    entity_type: &str,
    steps: &[String],
) -> Result<StrippedNames, Refusal> {
    let refusal = |error: rusqlite::Error| {
        solve_refusal(
            format!("Unable to index session registry names: {error}"),
            json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
            "Repair the registry index, then rerun canon session solve",
        )
    };
    let mut statement = connection
        .prepare("SELECT input, canonical_id, rule_id FROM entries")
        .map_err(refusal)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(refusal)?;
    let mut names = StrippedNames::new();
    for row in rows {
        let (input, canonical_id, rule_id) = row.map_err(refusal)?;
        if rule_id.starts_with("SESSION_KEY_") || rule_id == "SUPERSEDED_ID_ALIAS" {
            continue;
        }
        names
            .entry((entity_type.to_string(), normalize_name(&input, steps)))
            .or_default()
            .insert(canonical_id);
    }
    Ok(names)
}

struct CommitPlanContext<'a> {
    entity_kind: &'a str,
    alias_file: &'a str,
    key_file: Option<&'a str>,
    canonical_type: &'a str,
    session_id: &'a str,
    solve_hash: &'a str,
    registry_version: &'a str,
    observation_values: &'a BTreeMap<String, Vec<Value>>,
    /// The session's entity kinds in commit order.
    kind_order: &'a [&'a str],
    /// Clusters an earlier kind's commit minted in this run, as
    /// cluster id to canonical id.
    committed_ids: &'a BTreeMap<String, String>,
}

struct SessionCommitPlan {
    entries: Vec<SessionCommitEntry>,
    skipped: Vec<SessionCommitSkipped>,
    relations: Vec<SessionCommitRelation>,
}

/// An observation of a shared spelling belongs to the cluster that holds its
/// key value; any other observation belongs wherever its surface is.
fn observation_belongs_to_cluster(
    value: &Value,
    cluster: &SessionSolveCluster,
    shared_names: &[session::SessionSharedName],
) -> bool {
    let Some(surface) = value.get("surface").and_then(Value::as_str) else {
        return true;
    };
    shared_names
        .iter()
        .filter(|shared| shared.surface == ascii_trim(surface))
        .all(|shared| {
            let held = value
                .get("keys")
                .and_then(Value::as_object)
                .and_then(|keys| {
                    keys.iter().find_map(|(key, raw)| {
                        (canonical_key_namespace(key) == shared.namespace)
                            .then(|| value_to_key_value(key, raw.clone()))
                            .flatten()
                    })
                })
                .and_then(|(namespace, raw)| canonical_key_value(&namespace, &raw));
            match held {
                Some(held) => cluster
                    .keys
                    .get(&shared.namespace)
                    .is_some_and(|values| values.contains(&held)),
                None => true,
            }
        })
}

fn commit_shared_names(
    artifact: &SessionSolveArtifact,
    output: &session::SessionCommitOutput,
) -> Vec<session::SessionSharedName> {
    artifact
        .shared_names
        .iter()
        .map(|shared| {
            let mut shared = shared.clone();
            for member in &mut shared.members {
                let Some(cluster_id) = member.cluster_id.as_ref() else {
                    continue;
                };
                member.canonical_id = output
                    .minted
                    .iter()
                    .map(|item| (&item.cluster_id, &item.canonical_id))
                    .chain(
                        output
                            .attached
                            .iter()
                            .map(|item| (&item.cluster_id, &item.canonical_id)),
                    )
                    .find(|(candidate, _)| *candidate == cluster_id)
                    .map(|(_, canonical_id)| canonical_id.clone());
            }
            shared
        })
        .collect()
}

pub(super) fn aggregate_registry_metadata(
    parts: &[(String, SessionSolveRegistry)],
) -> SessionSolveRegistry {
    if let Some((_, only)) = parts.first().filter(|_| parts.len() == 1) {
        return only.clone();
    }
    let mut bytes = Vec::new();
    for (kind, metadata) in parts {
        bytes.extend_from_slice(kind.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(metadata.id.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(metadata.version.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(metadata.snapshot_hash.as_bytes());
        bytes.push(0xff);
    }
    let mut escrow_bytes = Vec::new();
    for (kind, metadata) in parts {
        escrow_bytes.extend_from_slice(kind.as_bytes());
        escrow_bytes.push(0);
        escrow_bytes.extend_from_slice(metadata.escrow_snapshot_hash.as_bytes());
        escrow_bytes.push(0xff);
    }
    SessionSolveRegistry {
        id: parts
            .iter()
            .map(|(kind, metadata)| format!("{kind}={}", metadata.id))
            .collect::<Vec<_>>()
            .join(","),
        version: parts
            .iter()
            .map(|(kind, metadata)| format!("{kind}={}", metadata.version))
            .collect::<Vec<_>>()
            .join(","),
        snapshot_hash: hash_bytes(&bytes),
        escrow_snapshot_hash: hash_bytes(&escrow_bytes),
    }
}

fn load_registry_info(
    registry_path: &Path,
    observations: &[Observation],
    evidence: &[crate::entity::evidence_ir::EvidenceRecord],
    entity_type: &str,
    rules: &SessionRules,
) -> Result<RegistryInfo, Refusal> {
    let incumbent_attach_steps = &rules.incumbent_attach_steps;
    let loaded = registry::load_registry(registry_path).map_err(|error| Refusal {
        code: RefusalCode::EBadRegistry,
        message: format!(
            "Unable to load session registry '{}': {error}",
            registry_path.display()
        ),
        detail: json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
        next_command: Some("Repair the registry, then rerun canon session solve".to_string()),
    })?;
    let memory = crate::entity::runtime::incumbent::load_incumbent_memory(registry_path).map_err(
        |error| {
            solve_refusal(
                format!(
                    "Unable to load registry memory '{}': {error}",
                    registry_path.display()
                ),
                json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
                "Repair registry memory sidecars, then rerun canon session solve",
            )
        },
    )?;
    let observation_kinds = observations
        .iter()
        .map(|observation| {
            (
                observation.obs_id.as_str(),
                observation.entity_type.as_str(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut endpoint_targets = BTreeMap::new();
    for record in evidence {
        let Some((left, right)) = pair_target(record) else {
            continue;
        };
        let left_kind = observation_kinds.get(left).copied();
        let right_kind = observation_kinds.get(right).copied();
        if left_kind
            .or(right_kind)
            .is_some_and(|kind| kind != entity_type)
        {
            continue;
        }
        for target in [left, right] {
            if let Some((target, spec)) = registry_endpoint_spec(target) {
                endpoint_targets.insert(target, spec);
            }
        }
    }
    for observation in observations {
        for (namespace, value) in &observation.keys {
            let target = format!("registry:key:{namespace}:{value}");
            endpoint_targets
                .entry(target)
                .or_insert_with(|| RegistryEndpointSpec::Key {
                    namespace: namespace.clone(),
                    value: value.clone(),
                });
        }
    }
    for fact in &memory.cannot_link_facts {
        for key in [&fact.left_key, &fact.right_key] {
            if let Some((target, spec)) = registry_endpoint_spec(key) {
                endpoint_targets.entry(target).or_insert(spec);
            } else if !key.contains(':') && !key.starts_with("surface:") {
                endpoint_targets
                    .entry((*key).clone())
                    .or_insert_with(|| RegistryEndpointSpec::CanonicalId((*key).clone()));
            }
        }
    }
    let mut values = observations
        .iter()
        .map(|observation| (observation.surface.clone(), ()))
        .collect::<HashMap<_, _>>();
    for spec in endpoint_targets.values() {
        match spec {
            RegistryEndpointSpec::Alias(surface)
            | RegistryEndpointSpec::Key { value: surface, .. } => {
                values.insert(surface.clone(), ());
            }
            RegistryEndpointSpec::CanonicalId(_) => {}
        }
    }
    for observation in observations {
        for (namespace, value) in &observation.keys {
            values.extend(
                key_lookup_values(namespace, value)
                    .into_iter()
                    .map(|value| (value, ())),
            );
        }
    }
    for spec in endpoint_targets.values() {
        if let RegistryEndpointSpec::Key { namespace, value } = spec {
            values.extend(
                key_lookup_values(namespace, value)
                    .into_iter()
                    .map(|value| (value, ())),
            );
        }
    }
    let resolved = lookup::resolve_values(
        &loaded,
        &InputValues {
            values,
            special: HashMap::<SpecialReason, usize>::new(),
            format: InputFormat::Jsonl,
            delimiter: None,
            source_hash: None,
            source_bytes: None,
        },
    )
    .map_err(|error| Refusal {
        code: RefusalCode::EBadRegistry,
        message: format!("Unable to perform exact registry lookup: {error}"),
        detail: json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
        next_command: Some("Repair the registry index, then rerun canon session solve".to_string()),
    })?;
    let mappings = resolved
        .mappings
        .into_iter()
        .map(|mapping| (mapping.input.clone(), mapping))
        .collect::<BTreeMap<_, _>>();
    // A registry that opted in to the role scope answers an observation with
    // context.role = R from the entry scoped role=R first, then the unscoped one.
    let mut role_incumbents = Vec::new();
    if loaded
        .scope_policy
        .optional_dimensions
        .iter()
        .any(|dimension| dimension == "role")
    {
        let roles = observations
            .iter()
            .filter_map(|observation| observation.role.clone())
            .collect::<BTreeSet<_>>();
        for role in roles {
            let Some(scope) = registry::parse_scope_flag_bindings(&[format!("role={role}")])
                .ok()
                .flatten()
            else {
                continue;
            };
            let surfaces = observations
                .iter()
                .filter(|observation| observation.role.as_deref() == Some(role.as_str()))
                .map(|observation| (observation.surface.clone(), ()))
                .collect::<HashMap<_, _>>();
            let scoped = lookup::resolve_values_with_context(
                &loaded,
                &InputValues {
                    values: surfaces,
                    special: HashMap::<SpecialReason, usize>::new(),
                    format: InputFormat::Jsonl,
                    delimiter: None,
                    source_hash: None,
                    source_bytes: None,
                },
                &lookup::ExactLookupContext {
                    namespace: None,
                    scope: Some(scope),
                },
            )
            .map_err(|error| Refusal {
                code: RefusalCode::EBadRegistry,
                message: format!("Unable to perform role-scoped registry lookup: {error}"),
                detail: json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
                next_command: Some(
                    "Repair the registry index, then rerun canon session solve".to_string(),
                ),
            })?;
            for mapping in scoped.mappings {
                let unscoped = mappings
                    .get(&mapping.input)
                    .map(|m| m.canonical_id.as_str());
                if unscoped != Some(mapping.canonical_id.as_str()) {
                    role_incumbents.push((
                        mapping.input.clone(),
                        role.clone(),
                        mapping.canonical_id.clone(),
                    ));
                }
            }
        }
    }
    let incumbents = observations
        .iter()
        .filter_map(|observation| {
            mappings
                .get(&observation.surface)
                .map(|mapping| (observation.node_key.clone(), mapping.canonical_id.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    let held_keys = observations
        .iter()
        .flat_map(|observation| observation.keys.iter())
        .filter_map(|(namespace, value)| {
            let mapping = key_lookup_values(namespace, value)
                .iter()
                .find_map(|input| mappings.get(input))?;
            Some((
                (namespace.clone(), value.clone()),
                mapping.canonical_id.clone(),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let mut canonical_ids = incumbents.values().cloned().collect::<BTreeSet<_>>();
    if rules
        .key_rules
        .values()
        .any(|rule| rule.unless_shared_key.is_some())
    {
        canonical_ids.extend(role_incumbents.iter().map(|(_, _, id)| id.clone()));
    }
    canonical_ids.extend(
        mappings
            .values()
            .map(|mapping| mapping.canonical_id.clone()),
    );
    canonical_ids.extend(endpoint_targets.values().filter_map(|spec| match spec {
        RegistryEndpointSpec::CanonicalId(canonical_id) => Some(canonical_id.clone()),
        RegistryEndpointSpec::Alias(_) | RegistryEndpointSpec::Key { .. } => None,
    }));
    let connection = Connection::open(&loaded.db_path).map_err(|error| {
        solve_refusal(
            format!("Unable to open session registry index: {error}"),
            json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
            "Repair the registry index, then rerun canon session solve",
        )
    })?;
    let mut rows_by_id = BTreeMap::new();
    for canonical_id in canonical_ids {
        rows_by_id.insert(
            canonical_id.clone(),
            registry_rows_for_id(&connection, registry_path, &canonical_id)?,
        );
    }
    let incumbent_keys = rows_by_id
        .iter()
        .map(|(canonical_id, rows)| {
            (
                format!("{}\u{0}{canonical_id}", entity_type),
                key_values(rows),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut endpoints = BTreeMap::new();
    for (target, spec) in endpoint_targets {
        let endpoint = match spec {
            RegistryEndpointSpec::Alias(surface) => {
                mappings.get(&surface).map(|mapping| RegistryEndpoint {
                    entity_type: entity_type.to_string(),
                    node_key: format!("{entity_type}\u{0}{surface}"),
                    surface,
                    canonical_id: mapping.canonical_id.clone(),
                    keys: incumbent_keys
                        .get(&format!("{}\u{0}{}", entity_type, mapping.canonical_id))
                        .cloned()
                        .unwrap_or_default(),
                    alias_endpoint: true,
                })
            }
            RegistryEndpointSpec::Key { namespace, value } => {
                let namespace = canonical_key_namespace(&namespace);
                let Some(value) = canonical_key_value(&namespace, &value) else {
                    continue;
                };
                let expected_rule = format!("SESSION_KEY_{}", namespace.to_ascii_uppercase());
                mappings
                    .values()
                    .find(|mapping| {
                        mapping.rule_id == expected_rule
                            && canonical_key_value(&namespace, &mapping.input).as_deref()
                                == Some(value.as_str())
                    })
                    .map(|mapping| {
                        let mut keys = incumbent_keys
                            .get(&format!("{}\u{0}{}", entity_type, mapping.canonical_id))
                            .cloned()
                            .unwrap_or_default();
                        keys.entry(namespace.clone())
                            .or_default()
                            .insert(value.clone());
                        RegistryEndpoint {
                            entity_type: entity_type.to_string(),
                            node_key: format!("{entity_type}\u{0}{value}"),
                            surface: value,
                            canonical_id: mapping.canonical_id.clone(),
                            keys,
                            alias_endpoint: false,
                        }
                    })
            }
            RegistryEndpointSpec::CanonicalId(canonical_id) => {
                rows_by_id.get(&canonical_id).and_then(|rows| {
                    (!rows.is_empty()).then(|| RegistryEndpoint {
                        entity_type: entity_type.to_string(),
                        node_key: format!("registry\u{0}{canonical_id}"),
                        surface: target.clone(),
                        canonical_id,
                        keys: key_values(rows),
                        alias_endpoint: false,
                    })
                })
            }
        };
        if let Some(endpoint) = endpoint {
            endpoints.insert(target, endpoint);
        }
    }
    let stripped_names = if incumbent_attach_steps
        .iter()
        .any(|step| step == STRIP_LEGAL_SUFFIX_STEP)
    {
        load_stripped_names(
            &connection,
            registry_path,
            entity_type,
            incumbent_attach_steps,
        )?
    } else {
        StrippedNames::new()
    };
    let snapshot_hash =
        registry_snapshot_hash(registry_path, &loaded.meta.id, &loaded.meta.version)?;
    Ok(RegistryInfo {
        stripped_names,
        metadata: SessionSolveRegistry {
            id: loaded.meta.id,
            version: loaded.meta.version,
            snapshot_hash,
            escrow_snapshot_hash: memory.registry.escrow_snapshot_hash,
        },
        incumbents,
        incumbent_keys,
        endpoints,
        cannot_link_facts: memory.cannot_link_facts,
        pending_clusters: memory.pending_clusters,
        role_incumbents,
        held_keys,
    })
}

#[derive(Default)]
struct MemoryKeyIndex<'a> {
    surfaces: BTreeMap<&'a str, Vec<&'a str>>,
    incumbent_ids: BTreeMap<&'a str, Vec<&'a str>>,
    typed_keys: BTreeMap<&'a str, BTreeMap<&'a str, Vec<&'a str>>>,
}

impl<'a> MemoryKeyIndex<'a> {
    fn new(
        nodes: &'a BTreeMap<String, Node>,
        endpoints: &'a BTreeMap<String, RegistryEndpoint>,
    ) -> Self {
        let mut index = Self::default();
        for (node_key, node) in nodes {
            index
                .surfaces
                .entry(&node.surface)
                .or_default()
                .push(node_key);
            if let Some(id) = node.incumbent_canonical_id.as_deref() {
                index.incumbent_ids.entry(id).or_default().push(node_key);
            }
            index.add_keys(node_key, node.keys.iter().chain(&node.observed_keys));
        }
        for endpoint in endpoints.values() {
            index.add_keys(&endpoint.node_key, &endpoint.keys);
        }
        index
    }

    fn add_keys(
        &mut self,
        node_key: &'a str,
        keys: impl IntoIterator<Item = (&'a String, &'a BTreeSet<String>)>,
    ) {
        for (namespace, values) in keys {
            let namespace_keys = self.typed_keys.entry(namespace).or_default();
            for value in values {
                namespace_keys.entry(value).or_default().push(node_key);
            }
        }
    }

    fn resolve(
        &self,
        key: &str,
        endpoints: &'a BTreeMap<String, RegistryEndpoint>,
    ) -> BTreeSet<&'a str> {
        let endpoint = endpoints
            .get(key)
            .map(|endpoint| endpoint.node_key.as_str());
        let surface = key
            .strip_prefix("surface:")
            .and_then(|surface| self.surfaces.get(surface));
        let typed = key
            .strip_prefix("registry:key:")
            .unwrap_or(key)
            .split_once(':')
            .and_then(|(namespace, value)| {
                let namespace = canonical_key_namespace(namespace);
                let value =
                    canonical_key_value(&namespace, value).unwrap_or_else(|| value.to_string());
                self.typed_keys.get(namespace.as_str())?.get(value.as_str())
            });
        endpoint
            .into_iter()
            .chain(
                [
                    surface,
                    self.surfaces.get(key),
                    self.incumbent_ids.get(key),
                    typed,
                ]
                .into_iter()
                .flatten()
                .flatten()
                .copied(),
            )
            .collect()
    }
}

struct PendingReviewIndex<'a> {
    records: &'a [PendingClusterRecord],
    by_surface: BTreeMap<&'a str, Vec<usize>>,
}

impl<'a> PendingReviewIndex<'a> {
    fn new(records: &'a [PendingClusterRecord]) -> Self {
        let mut by_surface = BTreeMap::<&str, Vec<usize>>::new();
        for (ordinal, record) in records.iter().enumerate() {
            for surface in &record.surfaces {
                let postings = by_surface.entry(surface).or_default();
                if postings.last() != Some(&ordinal) {
                    postings.push(ordinal);
                }
            }
        }
        Self {
            records,
            by_surface,
        }
    }

    fn for_pair(&self, keys: (&str, &str), surfaces: Option<(&str, &str)>) -> Option<&'a str> {
        self.minimum_escrow(keys)
            .into_iter()
            .chain(surfaces.and_then(|pair| self.minimum_escrow(pair)))
            .min()
    }

    fn minimum_escrow(&self, (left, right): (&str, &str)) -> Option<&'a str> {
        // Intersect record ordinals because distinct records can share an escrow ID.
        let left = self.by_surface.get(left)?;
        let right = self.by_surface.get(right)?;
        let (shorter, longer) = if left.len() <= right.len() {
            (left, right)
        } else {
            (right, left)
        };
        shorter
            .iter()
            .filter(|ordinal| longer.binary_search(ordinal).is_ok())
            .map(|&ordinal| self.records[ordinal].escrow_id.as_str())
            .min()
    }
}

fn generated_pending_id(left_surface: &str, right_surface: &str) -> String {
    let (left, right) = ordered_pair(left_surface, right_surface);
    let digest = blake3::hash(format!("{left}\n{right}").as_bytes())
        .to_hex()
        .to_string();
    format!("OE-{}", &digest[..12])
}

pub(super) fn registry_escrow_snapshot_hash(path: &Path) -> Result<String, Refusal> {
    crate::entity::runtime::incumbent::escrow_snapshot_hash(path).map_err(|error| {
        solve_refusal(
            format!(
                "Unable to hash registry memory '{}': {error}",
                path.display()
            ),
            json!({"registry": path.display().to_string(), "writes_performed": false}),
            "Repair registry memory sidecars, then rerun canon session solve",
        )
    })
}

#[derive(Debug, Clone)]
enum RegistryEndpointSpec {
    CanonicalId(String),
    Alias(String),
    Key { namespace: String, value: String },
}

fn registry_endpoint_spec(target: &str) -> Option<(String, RegistryEndpointSpec)> {
    if let Some(alias) = target.strip_prefix("registry:alias:") {
        return (!alias.is_empty()).then(|| {
            (
                target.to_string(),
                RegistryEndpointSpec::Alias(alias.to_string()),
            )
        });
    }
    if let Some(key) = target.strip_prefix("registry:key:") {
        let (namespace, value) = key.split_once(':')?;
        if namespace.is_empty() || value.is_empty() {
            return None;
        }
        return Some((
            target.to_string(),
            RegistryEndpointSpec::Key {
                namespace: namespace.to_string(),
                value: value.to_string(),
            },
        ));
    }
    target
        .strip_prefix("registry:")
        .filter(|canonical_id| !canonical_id.is_empty())
        .map(|canonical_id| {
            (
                target.to_string(),
                RegistryEndpointSpec::CanonicalId(canonical_id.to_string()),
            )
        })
}

#[derive(Debug, Clone)]
struct RegistryRow {
    rule_id: String,
    input: String,
}

fn registry_rows_for_id(
    connection: &Connection,
    registry_path: &Path,
    canonical_id: &str,
) -> Result<Vec<RegistryRow>, Refusal> {
    let mut statement = connection
        .prepare(
            "SELECT input, rule_id FROM entries WHERE canonical_id = ?1 ORDER BY source_file, entry_order",
        )
        .map_err(|error| {
            solve_refusal(
                format!("Unable to query registry entries for {canonical_id}: {error}"),
                json!({"registry": registry_path.display().to_string(), "canonical_id": canonical_id, "writes_performed": false}),
                "Repair the registry index, then rerun canon session solve",
            )
        })?;
    statement
        .query_map(params![canonical_id], |row| {
            Ok(RegistryRow {
                input: row.get(0)?,
                rule_id: row.get(1)?,
            })
        })
        .map_err(|error| {
            solve_refusal(
                format!("Unable to read registry entries for {canonical_id}: {error}"),
                json!({"registry": registry_path.display().to_string(), "canonical_id": canonical_id, "writes_performed": false}),
                "Repair the registry index, then rerun canon session solve",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            solve_refusal(
                format!("Unable to decode registry entries for {canonical_id}: {error}"),
                json!({"registry": registry_path.display().to_string(), "canonical_id": canonical_id, "writes_performed": false}),
                "Repair the registry index, then rerun canon session solve",
            )
        })
}

fn key_values(rows: &[RegistryRow]) -> BTreeMap<String, BTreeSet<String>> {
    let mut keys = BTreeMap::new();
    for row in rows {
        let Some(namespace) = row.rule_id.strip_prefix("SESSION_KEY_") else {
            continue;
        };
        let namespace = canonical_key_namespace(namespace);
        let Some(value) = canonical_key_value(&namespace, &row.input) else {
            continue;
        };
        keys.entry(namespace)
            .or_insert_with(BTreeSet::new)
            .insert(value);
    }
    keys
}

fn canonical_key_namespace(namespace: &str) -> String {
    match KeyNamespace::from_name(namespace) {
        KeyNamespace::Opaque => namespace.trim().to_ascii_lowercase(),
        known => known.name().to_string(),
    }
}

fn canonical_key_value(namespace: &str, value: &str) -> Option<String> {
    KeyNamespace::from_name(namespace).canonicalise(value).ok()
}

fn key_lookup_values(namespace: &str, value: &str) -> Vec<String> {
    let Some(canonical) = canonical_key_value(namespace, value) else {
        return Vec::new();
    };
    if KeyNamespace::from_name(namespace) != KeyNamespace::Cik {
        return vec![canonical];
    }
    let mut values = vec![canonical.clone()];
    for width in (canonical.len() + 1)..=10 {
        values.push(format!("{:0>width$}", canonical, width = width));
    }
    values
}

pub(super) fn registry_snapshot_hash(
    path: &Path,
    id: &str,
    version: &str,
) -> Result<String, Refusal> {
    let mut files = Vec::new();
    collect_registry_files(path, path, &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut bytes = Vec::new();
    bytes.extend_from_slice(id.as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(version.as_bytes());
    bytes.push(0xff);
    for (relative, digest) in files {
        bytes.extend_from_slice(relative.as_bytes());
        bytes.push(0);
        bytes.extend_from_slice(digest.as_bytes());
        bytes.push(0xff);
    }
    Ok(hash_bytes(&bytes))
}

fn collect_registry_files(
    root: &Path,
    path: &Path,
    output: &mut Vec<(String, String)>,
) -> Result<(), Refusal> {
    let mut entries = fs::read_dir(path)
        .map_err(|error| {
            solve_refusal(
                format!(
                    "Unable to read registry directory '{}': {error}",
                    path.display()
                ),
                json!({"registry": root.display().to_string(), "writes_performed": false}),
                "Repair the registry directory, then rerun canon session solve",
            )
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            solve_refusal(
                format!(
                    "Unable to enumerate registry directory '{}': {error}",
                    path.display()
                ),
                json!({"registry": root.display().to_string(), "writes_performed": false}),
                "Repair the registry directory, then rerun canon session solve",
            )
        })?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let child = entry.path();
        if child.is_dir() {
            collect_registry_files(root, &child, output)?;
        } else if child.is_file()
            && child.file_name().and_then(|name| name.to_str()) != Some("registry.json")
        {
            let relative = child
                .strip_prefix(root)
                .map_err(|error| {
                    solve_refusal(
                        format!(
                            "Unable to relativize registry path '{}': {error}",
                            child.display()
                        ),
                        json!({"registry": root.display().to_string(), "writes_performed": false}),
                        "Repair the registry directory, then rerun canon session solve",
                    )
                })?
                .to_string_lossy()
                .replace('\\', "/");
            let content = fs::read(&child).map_err(|error| {
                solve_refusal(
                    format!("Unable to read registry sidecar '{}': {error}", child.display()),
                    json!({"registry": root.display().to_string(), "path": relative, "writes_performed": false}),
                    "Repair the registry directory, then rerun canon session solve",
                )
            })?;
            output.push((relative, hash_bytes(&content)));
        }
    }
    Ok(())
}

fn build_nodes(
    observations: Vec<Observation>,
    incumbents: BTreeMap<String, String>,
    incumbent_keys: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
    endpoints: BTreeMap<String, RegistryEndpoint>,
) -> (BTreeMap<String, Node>, BTreeMap<String, Observation>) {
    let mut nodes = BTreeMap::new();
    let mut by_id = BTreeMap::new();
    for observation in observations {
        let incumbent_canonical_id = incumbents.get(&observation.node_key).cloned();
        let node = nodes
            .entry(observation.node_key.clone())
            .or_insert_with(|| Node {
                surface: observation.surface.clone(),
                observation_ids: BTreeSet::new(),
                keys: BTreeMap::new(),
                observed_keys: BTreeMap::new(),
                incumbent_key_conflicts: BTreeSet::new(),
                incumbent_canonical_id: incumbent_canonical_id.clone(),
            });
        if node.incumbent_canonical_id.is_none() {
            node.incumbent_canonical_id = incumbent_canonical_id.clone();
        }
        node.observation_ids.insert(observation.obs_id.clone());
        for (key, value) in &observation.keys {
            node.keys
                .entry(key.clone())
                .or_default()
                .insert(value.clone());
            node.observed_keys
                .entry(key.clone())
                .or_default()
                .insert(value.clone());
        }
        if let Some(canonical_id) = incumbent_canonical_id
            && let Some(existing_keys) =
                incumbent_keys.get(&format!("{}\u{0}{canonical_id}", observation.entity_type))
        {
            for (namespace, value) in &observation.keys {
                if existing_keys
                    .get(namespace)
                    .is_some_and(|values| !values.is_empty() && !values.contains(value))
                {
                    node.incumbent_key_conflicts.insert(namespace.clone());
                }
            }
            merge_node_keys(&mut node.keys, existing_keys);
        }
        by_id.insert(observation.obs_id.clone(), observation);
    }
    for endpoint in endpoints.values() {
        let node = nodes
            .entry(endpoint.node_key.clone())
            .or_insert_with(|| Node {
                surface: endpoint.surface.clone(),
                observation_ids: BTreeSet::new(),
                keys: BTreeMap::new(),
                observed_keys: BTreeMap::new(),
                incumbent_key_conflicts: BTreeSet::new(),
                incumbent_canonical_id: Some(endpoint.canonical_id.clone()),
            });
        if node.incumbent_canonical_id.is_none() {
            node.incumbent_canonical_id = Some(endpoint.canonical_id.clone());
        }
        merge_node_keys(&mut node.keys, &endpoint.keys);
    }
    (nodes, by_id)
}

fn merge_node_keys(
    destination: &mut BTreeMap<String, BTreeSet<String>>,
    source: &BTreeMap<String, BTreeSet<String>>,
) {
    for (namespace, values) in source {
        destination
            .entry(namespace.clone())
            .or_default()
            .extend(values.iter().cloned());
    }
}

fn derive_same_key_edges(
    observations: &BTreeMap<String, Observation>,
    rules: &SessionRules,
    edge_facts: &mut BTreeMap<(String, String), EdgeFacts>,
    derived_evidence: &mut Vec<crate::entity::evidence_ir::EvidenceRecord>,
) -> Result<(), Refusal> {
    for (namespace, key_rule) in &rules.key_rules {
        let mut values = BTreeMap::<(String, String), Vec<&Observation>>::new();
        for observation in observations.values() {
            if let Some(value) = observation.keys.get(namespace) {
                values
                    .entry((observation.entity_type.clone(), value.clone()))
                    .or_default()
                    .push(observation);
            }
        }
        for ((_, value), mut members) in values {
            members.sort_by(|left, right| left.obs_id.cmp(&right.obs_id));
            let Some(anchor) = members.first() else {
                continue;
            };
            for member in members.iter().skip(1) {
                if anchor.node_key == member.node_key {
                    continue;
                }
                let (left, right) = ordered_pair(&anchor.node_key, &member.node_key);
                let record =
                    derived_same_key_record(&anchor.obs_id, &member.obs_id, namespace, &value)?;
                let evidence_id = record.evidence_id.clone();
                let facts = edge_facts
                    .entry((left.clone(), right.clone()))
                    .or_insert_with(|| EdgeFacts {
                        left,
                        right,
                        ..EdgeFacts::default()
                    });
                facts.evidence_types.insert("same_key".to_string());
                facts.authoritative_same_key |= key_rule.authoritative;
                facts.evidence_ids.insert(evidence_id);
                facts.obs_ids.insert(anchor.obs_id.clone());
                facts.obs_ids.insert(member.obs_id.clone());
                facts.positive = true;
                facts.hits.push(hit_for_type("same_key", &record));
                derived_evidence.push(record);
            }
        }
    }
    Ok(())
}

fn derive_registry_key_edges(
    observations: &BTreeMap<String, Observation>,
    endpoints: &BTreeMap<String, RegistryEndpoint>,
    rules: &SessionRules,
    edge_facts: &mut BTreeMap<(String, String), EdgeFacts>,
    derived_evidence: &mut Vec<crate::entity::evidence_ir::EvidenceRecord>,
) -> Result<(), Refusal> {
    for (target, endpoint) in endpoints {
        let Some(key_spec) = target.strip_prefix("registry:key:") else {
            continue;
        };
        let Some((namespace, value)) = key_spec.split_once(':') else {
            continue;
        };
        let namespace = canonical_key_namespace(namespace);
        let Some(value) = canonical_key_value(&namespace, value) else {
            continue;
        };
        if !rules.is_authoritative_key(&namespace) {
            continue;
        }
        for observation in observations.values().filter(|observation| {
            observation.entity_type.as_str() == endpoint.entity_type.as_str()
                && observation.keys.get(&namespace).is_some_and(|key| {
                    canonical_key_value(&namespace, key).as_deref() == Some(value.as_str())
                })
        }) {
            if observation.node_key == endpoint.node_key {
                continue;
            }
            let (left, right) = ordered_pair(&observation.node_key, &endpoint.node_key);
            let record = derived_same_key_record(&observation.obs_id, target, &namespace, &value)?;
            let evidence_id = record.evidence_id.clone();
            let facts = edge_facts
                .entry((left.clone(), right.clone()))
                .or_insert_with(|| EdgeFacts {
                    left,
                    right,
                    ..EdgeFacts::default()
                });
            facts.evidence_types.insert("same_key".to_string());
            facts.authoritative_same_key = true;
            facts.evidence_ids.insert(evidence_id);
            facts.obs_ids.insert(observation.obs_id.clone());
            facts.obs_ids.insert(target.clone());
            facts.positive = true;
            facts.hits.push(hit_for_type("same_key", &record));
            derived_evidence.push(record);
        }
    }
    Ok(())
}

fn derived_same_key_record(
    left_id: &str,
    right_id: &str,
    namespace: &str,
    value: &str,
) -> Result<crate::entity::evidence_ir::EvidenceRecord, Refusal> {
    use crate::entity::evidence_ir::{
        CANON_EVIDENCE_VERSION, EvidenceKind, EvidenceOperatorRef, EvidencePolicyRef,
        EvidenceProvenanceRef, EvidenceRecord, EvidenceTarget, canonicalize_record,
    };
    let source_id = format!("derived:same_key:{namespace}:{value}");
    let record = EvidenceRecord {
        version: CANON_EVIDENCE_VERSION.to_string(),
        evidence_id: String::new(),
        kind: EvidenceKind::PairSupport,
        target: EvidenceTarget::Pair {
            left_id: left_id.to_string(),
            right_id: right_id.to_string(),
        },
        operator: EvidenceOperatorRef {
            namespace: "session".to_string(),
            operator_id: "same_key".to_string(),
            operator_version: "v1".to_string(),
            adapter_id: None,
        },
        reason_code: "same_key".to_string(),
        policy: EvidencePolicyRef {
            policy_id: "canon.entity.session.solve".to_string(),
            policy_version: "v1".to_string(),
            content_hash: hash_bytes(namespace.as_bytes()),
        },
        authority_basis: None,
        scope: None,
        temporal_scope: None,
        provenance: vec![EvidenceProvenanceRef {
            source_type: "session".to_string(),
            source_id,
            locator: "derived".to_string(),
            content_hash: hash_bytes(value.as_bytes()),
            observed_at: None,
        }],
        measurements: Vec::new(),
        extensions: Vec::new(),
    };
    canonicalize_record(record).map_err(|error| {
        solve_refusal(
            format!("Derived same_key evidence is invalid: {error}"),
            json!({"namespace": namespace, "writes_performed": false}),
            "Repair the session observation keys, then rerun solve",
        )
    })
}

fn basis_object(
    record: &crate::entity::evidence_ir::EvidenceRecord,
) -> Option<&BTreeMap<String, crate::entity::evidence_ir::EvidenceExtensionValue>> {
    record
        .extensions
        .iter()
        .find_map(|extension| match extension.payload.get("basis")? {
            crate::entity::evidence_ir::EvidenceExtensionValue::Object(basis) => Some(basis),
            _ => None,
        })
}

/// The role of an asserted_alias that the source scopes to a role.
fn scoped_alias_role(record: &crate::entity::evidence_ir::EvidenceRecord) -> Option<String> {
    if record.operator.operator_id != "asserted_alias" {
        return None;
    }
    match basis_object(record)?.get("scope")? {
        crate::entity::evidence_ir::EvidenceExtensionValue::Object(scope) => {
            match scope.get("role")? {
                crate::entity::evidence_ir::EvidenceExtensionValue::String(role)
                    if !role.trim().is_empty() =>
                {
                    Some(role.trim().to_string())
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn build_scoped_aliases(
    records: &[crate::entity::evidence_ir::EvidenceRecord],
    observations: &BTreeMap<String, Observation>,
    cannot_link: impl Fn(&str, &str) -> bool,
) -> Vec<SessionSolveScopedAlias> {
    let mut aliases = records
        .iter()
        .filter_map(|record| {
            let role = scoped_alias_role(record)?;
            let (left, right) = pair_target(record)?;
            let subject = basis_string(record, "subject")?;
            let (subject_id, unit_id) = if subject == left {
                (left, right)
            } else if subject == right {
                (right, left)
            } else {
                return None;
            };
            let scoped = observations.get(subject_id)?;
            let unit = observations.get(unit_id)?;
            (scoped.entity_type == unit.entity_type
                && scoped.surface != unit.surface
                && !cannot_link(&scoped.node_key, &unit.node_key))
            .then(|| SessionSolveScopedAlias {
                surface: scoped.surface.clone(),
                role,
                unit_surface: unit.surface.clone(),
                entity_type: scoped.entity_type.clone(),
                evidence_id: record.evidence_id.clone(),
            })
        })
        .collect::<Vec<_>>();
    aliases.sort_by(|left, right| {
        (
            &left.unit_surface,
            &left.role,
            &left.surface,
            &left.evidence_id,
        )
            .cmp(&(
                &right.unit_surface,
                &right.role,
                &right.surface,
                &right.evidence_id,
            ))
    });
    aliases.dedup();
    aliases
}

/// What a stored evidence record says about a unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct UnitEvidenceInfo {
    /// Written by the structure stage from a listed unit phrase.
    pattern: bool,
    /// A human asserter or a supplied document citation.
    cited: bool,
}

fn unit_evidence_info(record: &crate::entity::evidence_ir::EvidenceRecord) -> UnitEvidenceInfo {
    let asserted_by =
        record
            .extensions
            .iter()
            .find_map(|extension| match extension.payload.get("asserted_by") {
                Some(crate::entity::evidence_ir::EvidenceExtensionValue::String(by)) => {
                    Some(by.as_str())
                }
                _ => None,
            });
    UnitEvidenceInfo {
        pattern: asserted_by
            .is_some_and(|by| by.starts_with("canon:") && by.contains(":name_structure:")),
        cited: asserted_by.is_some_and(|by| by.starts_with("human:"))
            || record
                .provenance
                .iter()
                .any(|provenance| !provenance.locator.starts_with("assertion:")),
    }
}

/// How a unit is established: a listed surface pattern, an asserted `part_of`
/// with a citation or a human asserter, or a different authoritative key.
/// Nothing else makes a unit; role, similarity and shared tokens never do.
pub(crate) fn classify_unit_evidence(
    pattern: bool,
    cited_relation: bool,
    distinct_key: bool,
) -> Option<&'static str> {
    if pattern {
        Some("surface_pattern")
    } else if cited_relation {
        Some("asserted_relation")
    } else if distinct_key {
        Some("distinct_key")
    } else {
        None
    }
}

fn clusters_have_distinct_key(
    left: Option<&SessionSolveCluster>,
    right: Option<&SessionSolveCluster>,
    authoritative_keys: &[String],
) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    authoritative_keys.iter().any(|namespace| {
        let namespace = canonical_key_namespace(namespace);
        match (left.keys.get(&namespace), right.keys.get(&namespace)) {
            (Some(left), Some(right)) if !left.is_empty() && !right.is_empty() => {
                !left.iter().any(|value| right.contains(value))
            }
            _ => false,
        }
    })
}

fn build_units(
    relations: &[SessionSolveRelation],
    clusters: &[SessionSolveCluster],
    unit_evidence: &BTreeMap<String, UnitEvidenceInfo>,
    authoritative_keys: &[String],
) -> Vec<SessionSolveUnit> {
    let mut units = relations
        .iter()
        .filter(|relation| relation.relation == "part_of")
        .filter_map(|relation| {
            let cluster = clusters
                .iter()
                .find(|cluster| cluster.surfaces.contains(&relation.subject_surface));
            let parent = clusters
                .iter()
                .find(|cluster| cluster.surfaces.contains(&relation.object_surface));
            let infos = relation
                .evidence_ids
                .iter()
                .filter_map(|id| unit_evidence.get(id))
                .collect::<Vec<_>>();
            let evidence = classify_unit_evidence(
                infos.iter().any(|info| info.pattern),
                infos.iter().any(|info| info.cited),
                clusters_have_distinct_key(cluster, parent, authoritative_keys),
            )?;
            Some(SessionSolveUnit {
                unit_surface: relation.subject_surface.clone(),
                part_of_surface: relation.object_surface.clone(),
                canonical_id: cluster.and_then(|cluster| cluster.incumbent_canonical_id.clone()),
                cluster_id: cluster
                    .filter(|cluster| cluster.incumbent_canonical_id.is_none())
                    .map(|cluster| cluster.cluster_id.clone()),
                evidence: evidence.to_string(),
                evidence_ids: relation.evidence_ids.clone(),
            })
        })
        .collect::<Vec<_>>();
    units.sort_by(|left, right| {
        (&left.unit_surface, &left.part_of_surface)
            .cmp(&(&right.unit_surface, &right.part_of_surface))
    });
    units.dedup();
    units
}

fn pair_target(record: &crate::entity::evidence_ir::EvidenceRecord) -> Option<(&str, &str)> {
    match &record.target {
        crate::entity::evidence_ir::EvidenceTarget::Pair { left_id, right_id } => {
            Some((left_id, right_id))
        }
        _ => None,
    }
}

fn resolve_target(
    target: &str,
    observations: &BTreeMap<String, Observation>,
    endpoints: &BTreeMap<String, RegistryEndpoint>,
) -> Option<TargetInfo> {
    if let Some(observation) = observations.get(target) {
        return Some(TargetInfo {
            node_key: observation.node_key.clone(),
            entity_type: observation.entity_type.clone(),
            surface: observation.surface.clone(),
            origin_components: observation.origin_components.clone(),
            alias_endpoint: false,
        });
    }
    endpoints.get(target).map(|endpoint| TargetInfo {
        node_key: endpoint.node_key.clone(),
        entity_type: endpoint.entity_type.clone(),
        surface: endpoint.surface.clone(),
        origin_components: BTreeSet::new(),
        alias_endpoint: endpoint.alias_endpoint,
    })
}

enum IncumbentVariant<'a> {
    No,
    Yes,
    /// Equal only with `strip_legal_suffix`; carries the committed side.
    BySuffix(&'a TargetInfo),
}

fn incumbent_variant<'a>(
    record: &crate::entity::evidence_ir::EvidenceRecord,
    left: &'a TargetInfo,
    right: &'a TargetInfo,
    steps: &[String],
) -> IncumbentVariant<'a> {
    let without_suffix_step = steps
        .iter()
        .filter(|step| step.as_str() != STRIP_LEGAL_SUFFIX_STEP)
        .cloned()
        .collect::<Vec<_>>();
    if is_incumbent_variant(record, left, right, &without_suffix_step) {
        IncumbentVariant::Yes
    } else if without_suffix_step.len() < steps.len()
        && is_incumbent_variant(record, left, right, steps)
    {
        IncumbentVariant::BySuffix(if left.alias_endpoint { left } else { right })
    } else {
        IncumbentVariant::No
    }
}

fn is_incumbent_variant(
    record: &crate::entity::evidence_ir::EvidenceRecord,
    left: &TargetInfo,
    right: &TargetInfo,
    steps: &[String],
) -> bool {
    if record.operator.operator_id != "name_equivalent"
        || steps.is_empty()
        || left.alias_endpoint == right.alias_endpoint
    {
        return false;
    }
    let Some(left_value) = basis_string(record, "left_value") else {
        return false;
    };
    let Some(right_value) = basis_string(record, "right_value") else {
        return false;
    };
    normalize_name(left_value, steps) == normalize_name(right_value, steps)
        && normalize_name(&left.surface, steps) == normalize_name(&right.surface, steps)
}

fn basis_string<'a>(
    record: &'a crate::entity::evidence_ir::EvidenceRecord,
    key: &str,
) -> Option<&'a str> {
    record.extensions.iter().find_map(|extension| {
        let crate::entity::evidence_ir::EvidenceExtensionValue::Object(basis) =
            extension.payload.get("basis")?
        else {
            return None;
        };
        match basis.get(key)? {
            crate::entity::evidence_ir::EvidenceExtensionValue::String(value) => {
                Some(value.as_str())
            }
            _ => None,
        }
    })
}

fn is_name_structure_derivation(record: &EvidenceRecord) -> bool {
    let Some(rule) = basis_string(record, "rule") else {
        return false;
    };
    rule.starts_with("name_structure:")
        && record.provenance.iter().any(|source| {
            source.source_type == "canon" && source.source_id.strip_prefix("derive:") == Some(rule)
        })
        && unit_evidence_info(record).pattern
}

fn is_derived_trade_name(record: &EvidenceRecord) -> bool {
    basis_string(record, "marker") == Some("dba")
        && basis_string(record, "matched") == Some("alternate")
        && record.provenance.iter().any(|source| {
            source.source_type == "canon" && source.source_id.starts_with("derive:name_structure:")
        })
}

fn is_distinct_adjudication(record: &EvidenceRecord) -> bool {
    record.operator.operator_id == "distinct"
        && record.authority_basis == Some(EvidenceAuthorityBasis::ReviewedConstraint)
        && record.provenance.iter().any(|source| {
            source.source_type == "adjudications" && source.locator.starts_with("adjudication:")
        })
}

fn normalize_name(value: &str, steps: &[String]) -> String {
    steps
        .iter()
        .fold(value.to_string(), |value, step| match step.as_str() {
            "casefold" => value.to_lowercase(),
            "strip_punctuation" => value
                .chars()
                .filter(|character| character.is_alphanumeric() || character.is_whitespace())
                .collect(),
            "collapse_whitespace" => value.split_whitespace().collect::<Vec<_>>().join(" "),
            STRIP_LEGAL_SUFFIX_STEP => {
                let analysis =
                    analyze_legal_suffixes(&value, LegalSuffixProfile::RegabFirmIdentity);
                // a name that is nothing but a legal form keeps itself
                if analysis.basename.is_empty() {
                    value
                } else {
                    analysis.basename
                }
            }
            _ => value,
        })
}

fn evidence_type(record: &crate::entity::evidence_ir::EvidenceRecord) -> String {
    let operator_id = record.operator.operator_id.trim();
    if TIER_A_TYPES.contains(&operator_id)
        || TIER_B_TYPES.contains(&operator_id)
        || RELATION_TYPES.contains(&operator_id)
        || DISTINCT_TYPES.contains(&operator_id)
    {
        operator_id.to_string()
    } else {
        record.reason_code.trim().to_string()
    }
}

pub(super) fn relation_value(record: &crate::entity::evidence_ir::EvidenceRecord) -> String {
    record
        .extensions
        .iter()
        .flat_map(|extension| extension.payload.iter())
        .find_map(|(key, value)| {
            (key == "relation").then(|| match value {
                crate::entity::evidence_ir::EvidenceExtensionValue::String(value) => value.clone(),
                _ => record.reason_code.clone(),
            })
        })
        .unwrap_or_else(|| record.reason_code.clone())
}

pub(super) fn relation_valid_time(
    record: &EvidenceRecord,
) -> Result<Option<TimeInterval>, Refusal> {
    let raw = if let Some(raw) = basis_object(record).and_then(|basis| basis.get("valid_time")) {
        json!(raw)
    } else if let Some(scope) = record
        .temporal_scope
        .as_ref()
        .filter(|scope| scope.start_at.is_some() || scope.end_at.is_some())
    {
        json!({"start_at": scope.start_at, "end_at": scope.end_at})
    } else {
        return Ok(None);
    };
    crate::temporal::relation::parse_valid_time(&raw).map(Some).map_err(|error| {
        solve_refusal(
            error.to_string(),
            json!({"reason":"invalid_valid_time","evidence_id":record.evidence_id,"writes_performed":false}),
            "Correct the relationship interval and rerun canon session solve",
        )
    })
}

pub(super) fn relation_subject_node(
    record: &crate::entity::evidence_ir::EvidenceRecord,
    left_target_id: &str,
    right_target_id: &str,
    left_node: &str,
    right_node: &str,
) -> String {
    let subject = record
        .extensions
        .iter()
        .find_map(|extension| {
            extension
                .payload
                .get("subject")
                .and_then(|value| match value {
                    crate::entity::evidence_ir::EvidenceExtensionValue::String(value) => {
                        Some(value.as_str())
                    }
                    _ => None,
                })
        })
        .or_else(|| basis_string(record, "subject"));
    match subject {
        Some(subject) if subject == right_target_id => right_node.to_string(),
        Some(subject) if subject == left_target_id => left_node.to_string(),
        _ => left_node.to_string(),
    }
}

fn read_related_registry_pairs(
    registry_path: &Path,
    declared_roles: &BTreeMap<String, String>,
) -> Result<BTreeSet<(String, String)>, Refusal> {
    let path = registry_path.join("relations.jsonl");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => {
            return Err(solve_refusal(
                format!(
                    "Unable to read registry relations '{}': {error}",
                    path.display()
                ),
                json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
                "Repair relations.jsonl, then rerun canon session solve",
            ));
        }
    };
    let text = std::str::from_utf8(&bytes).map_err(|error| {
        solve_refusal(
            format!(
                "Registry relations '{}' are not UTF-8: {error}",
                path.display()
            ),
            json!({"registry": registry_path.display().to_string(), "writes_performed": false}),
            "Repair relations.jsonl, then rerun canon session solve",
        )
    })?;
    let bindings = registry::relations::Bindings::load(registry_path)?;
    let mut pairs = BTreeSet::new();
    for (line, value) in text.lines().enumerate() {
        if value.trim().is_empty() {
            continue;
        }
        let fact = serde_json::from_str::<DirectedRelationFact>(value).map_err(|error| {
            solve_refusal(
                format!("Registry relation line {} is invalid: {error}", line + 1),
                json!({"registry": registry_path.display().to_string(), "line": line + 1, "writes_performed": false}),
                "Repair relations.jsonl, then rerun canon session solve",
            )
        })?;
        let fact = finalize_relation(fact).map_err(|error| {
            solve_refusal(
                format!("Registry relation line {} is not canonical: {error}", line + 1),
                json!({"registry": registry_path.display().to_string(), "line": line + 1, "writes_performed": false}),
                "Repair relations.jsonl, then rerun canon session solve",
            )
        })?;
        bindings.check(registry_path, &fact, line + 1)?;
        if !bindings.is_local(&fact.subject) || !bindings.is_local(&fact.object) {
            continue;
        }
        let (relation_name, vocabulary) = match &fact.relation {
            RelationKindRef::Extension {
                value, vocabulary, ..
            } => (value.as_str(), vocabulary.as_str()),
            RelationKindRef::Core { .. } => continue,
        };
        // A role relation ties a party to a deal or loan, not two parties to
        // each other. A declared role is known by its vocabulary; a fact an
        // earlier release wrote under the engine vocabulary for a name that
        // is now declared is known by the declaration.
        if ROLE_RELATIONS.contains(&relation_name)
            || vocabulary == crate::session::DECLARED_ROLE_VOCABULARY
            || declared_roles
                .values()
                .any(|declared| declared == relation_name)
        {
            continue;
        }
        pairs.insert(ordered_pair(
            &bindings.resolve(&fact.subject).expect("checked"),
            &bindings.resolve(&fact.object).expect("checked"),
        ));
    }
    Ok(pairs)
}

fn nodes_are_related(
    left: Option<&Node>,
    right: Option<&Node>,
    related_pairs: &BTreeSet<(String, String)>,
) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    let (Some(left_id), Some(right_id)) = (
        left.incumbent_canonical_id.as_deref(),
        right.incumbent_canonical_id.as_deref(),
    ) else {
        return false;
    };
    related_pairs.contains(&ordered_pair(left_id, right_id))
}

fn node_entity_type(node_key: &str) -> String {
    node_key
        .split_once('\0')
        .map(|(entity_type, _)| entity_type.to_string())
        .unwrap_or_else(|| "organisation".to_string())
}

fn read_role_relations(
    snapshot: &EntityPublicationSnapshot,
    declared_roles: &BTreeMap<String, String>,
) -> Result<Vec<SessionSolveRelation>, Refusal> {
    let mut relations = BTreeMap::<(String, String, String), SessionSolveRelation>::new();
    for logical_path in snapshot
        .logical_paths()
        .filter(|path| path.starts_with("observations/") && path.ends_with(".jsonl"))
    {
        let bytes = snapshot.read_logical_file(logical_path).ok_or_else(|| {
            solve_refusal(
                format!("Observation shard {logical_path} is missing"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation stream, then rerun canon session solve",
            )
        })?;
        let text = std::str::from_utf8(bytes).map_err(|error| {
            solve_refusal(
                format!("Observation shard {logical_path} is not UTF-8: {error}"),
                json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "writes_performed": false}),
                "Repair the observation stream, then rerun canon session solve",
            )
        })?;
        for (line, value) in text.lines().enumerate() {
            if value.trim().is_empty() {
                continue;
            }
            let raw = serde_json::from_str::<RawObservation>(value).map_err(|error| {
                solve_refusal(
                    format!(
                        "Observation shard {logical_path} line {} is invalid: {error}",
                        line + 1
                    ),
                    json!({"stream": SESSION_OBSERVATIONS_STREAM_ID, "line": line + 1, "writes_performed": false}),
                    "Repair the observation stream, then rerun canon session solve",
                )
            })?;
            let Some((role, declared_role)) = map_role(
                raw.context.get("role").or_else(|| raw.attrs.get("role")),
                declared_roles,
            ) else {
                continue;
            };
            let Some((object, object_type)) = role_object(&raw.context) else {
                continue;
            };
            let subject = ascii_trim(&raw.surface).to_string();
            let key = (subject.clone(), role.clone(), object.clone());
            let timestamp = role_timestamp(&raw.context, &raw.attrs);
            let relation = relations
                .entry(key)
                .or_insert_with(|| SessionSolveRelation {
                    left_surface: subject.clone(),
                    right_surface: object.clone(),
                    subject_surface: subject.clone(),
                    object_surface: object.clone(),
                    relation: role.clone(),
                    evidence_ids: Vec::new(),
                    subject_entity_type: ascii_trim(&raw.entity_type).to_string(),
                    object_entity_type: object_type.to_string(),
                    object_external_id: Some(object.clone()),
                    valid_time: TimeInterval::default(),
                    declared_role,
                });
            if let Some(timestamp) = timestamp {
                relation.valid_time.start_at = match relation.valid_time.start_at.take() {
                    Some(existing) => Some(existing.min(timestamp.clone())),
                    None => Some(timestamp.clone()),
                };
                relation.valid_time.end_at = match relation.valid_time.end_at.take() {
                    Some(existing) => Some(existing.max(timestamp)),
                    None => relation.valid_time.start_at.clone(),
                };
                relation.valid_time.start_bound = IntervalBoundary::Inclusive;
                relation.valid_time.end_bound = IntervalBoundary::Inclusive;
            }
        }
    }
    Ok(relations.into_values().collect())
}

/// The relation a role value writes and whether the session rules declared it
/// (`roles`). The engine's own roles come first; a role neither knows yields
/// no relation.
fn map_role(
    value: Option<&Value>,
    declared_roles: &BTreeMap<String, String>,
) -> Option<(String, bool)> {
    let role = value?.as_str()?.trim().to_ascii_lowercase();
    if let Some(relation) = built_in_role_relation(&role) {
        return Some((relation.to_string(), false));
    }
    declared_roles
        .get(&role)
        .map(|relation| (relation.clone(), true))
}

/// The relation of a role the engine itself knows.
pub(crate) fn built_in_role_relation(role: &str) -> Option<&'static str> {
    Some(match role {
        "sponsor" => "sponsor_of",
        "guarantor" => "guarantor_of",
        "borrower" => "borrower_of",
        "trustee" => "trustee_of",
        _ => return None,
    })
}

fn role_object(context: &BTreeMap<String, Value>) -> Option<(String, &'static str)> {
    [
        ("deal_id", "deal"),
        ("deal_cik", "deal"),
        ("deal", "deal"),
        ("loan_id", "loan"),
        ("loan", "loan"),
    ]
    .into_iter()
    .find_map(|(key, entity_type)| {
        context
            .get(key)
            .and_then(Value::as_str)
            .map(|value| (value.trim().to_string(), entity_type))
            .filter(|(value, _)| !value.is_empty())
    })
}

fn role_timestamp(
    context: &BTreeMap<String, Value>,
    attrs: &BTreeMap<String, Value>,
) -> Option<String> {
    context
        .get("as_of_date")
        .or_else(|| context.get("as_of"))
        .or_else(|| attrs.get("as_of_date"))
        .or_else(|| attrs.get("as_of"))
        .and_then(Value::as_str)
        .map(|value| {
            let value = value.trim();
            if value.len() == 10 && value.as_bytes().get(4) == Some(&b'-') {
                format!("{value}T00:00:00Z")
            } else {
                value.to_string()
            }
        })
        .filter(|value| !value.is_empty())
}

fn record_lineage(record: &crate::entity::evidence_ir::EvidenceRecord) -> Option<String> {
    record.extensions.iter().find_map(|extension| {
        extension
            .payload
            .get("lineage")
            .and_then(|value| match value {
                crate::entity::evidence_ir::EvidenceExtensionValue::String(value) => {
                    let value = ascii_trim(value);
                    (!value.is_empty()).then(|| value.to_string())
                }
                _ => None,
            })
    })
}

fn record_origin_components(
    record: &crate::entity::evidence_ir::EvidenceRecord,
) -> BTreeSet<BTreeSet<String>> {
    for extension in &record.extensions {
        let Some(crate::entity::evidence_ir::EvidenceExtensionValue::Object(ancestry)) =
            extension.payload.get("ancestry")
        else {
            continue;
        };
        if !matches!(
            ancestry.get("status"),
            Some(crate::entity::evidence_ir::EvidenceExtensionValue::String(status))
                if status == "known"
        ) {
            return BTreeSet::new();
        }
        let Some(crate::entity::evidence_ir::EvidenceExtensionValue::List(ids)) =
            ancestry.get("origin_source_ids")
        else {
            return BTreeSet::new();
        };
        let origins = ids
            .iter()
            .filter_map(|id| match id {
                crate::entity::evidence_ir::EvidenceExtensionValue::String(id) => Some(id.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        return if origins.is_empty() {
            BTreeSet::new()
        } else {
            BTreeSet::from([origins])
        };
    }
    record_lineage(record)
        .map(|lineage| BTreeSet::from([BTreeSet::from([lineage])]))
        .unwrap_or_default()
}

pub(crate) fn merge_origin_components(
    destination: &mut BTreeSet<BTreeSet<String>>,
    incoming: BTreeSet<BTreeSet<String>>,
) {
    for incoming_component in incoming {
        let mut merged = incoming_component;
        let overlapping = destination
            .iter()
            .filter(|existing| existing.iter().any(|origin| merged.contains(origin)))
            .cloned()
            .collect::<Vec<_>>();
        for existing in overlapping {
            destination.remove(&existing);
            merged.extend(existing);
        }
        destination.insert(merged);
    }
}

fn hit_for_type(
    evidence_type: &str,
    record: &crate::entity::evidence_ir::EvidenceRecord,
) -> EdgeEvidenceHit {
    let lane = if DISTINCT_TYPES.contains(&evidence_type) {
        ScoreLane::AntiMerge
    } else if RELATION_TYPES.contains(&evidence_type) {
        ScoreLane::RelationHint
    } else {
        ScoreLane::Support
    };
    EdgeEvidenceHit::new(
        lane,
        "session",
        evidence_type,
        evidence_type,
        ScoreUnits::ZERO,
        DISTINCT_TYPES.contains(&evidence_type),
        format!(
            "session evidence {} ({})",
            evidence_type, record.evidence_id
        ),
    )
}

fn is_positive_type(evidence_type: &str) -> bool {
    TIER_A_TYPES.contains(&evidence_type) || TIER_B_TYPES.contains(&evidence_type)
}

fn tier_for(facts: &EdgeFacts, rules: &SessionRules) -> Option<EdgeTier> {
    if !facts.positive
        || !facts
            .evidence_types
            .iter()
            .any(|kind| is_positive_type(kind))
    {
        return None;
    }
    if facts.variant_of_incumbent {
        return Some(EdgeTier::A);
    }
    if (facts.authoritative_same_key && facts.evidence_types.contains("same_key"))
        || facts
            .evidence_types
            .iter()
            .any(|kind| kind != "same_key" && rules.tier_a_types.contains(kind))
    {
        Some(EdgeTier::A)
    } else {
        if EvidenceRequirements::for_edge(facts, rules).qualifies() {
            Some(EdgeTier::B)
        } else {
            Some(EdgeTier::C)
        }
    }
}

fn has_positive_distinct(facts: &EdgeFacts) -> bool {
    facts
        .evidence_types
        .iter()
        .any(|evidence_type| DISTINCT_TYPES.contains(&evidence_type.as_str()))
        && facts
            .evidence_types
            .iter()
            .any(|evidence_type| is_positive_type(evidence_type))
}

fn exactly_one_authoritative_value(node: &Node, rules: &SessionRules) -> bool {
    rules
        .key_rules
        .iter()
        .filter(|(_, rule)| rule.authoritative && rule.single_valued)
        .filter_map(|(key, _)| node.keys.get(key))
        .filter(|values| values.len() == 1)
        .count()
        == 1
        && rules
            .key_rules
            .iter()
            .filter(|(_, rule)| rule.authoritative && rule.single_valued)
            .all(|(key, _)| node.keys.get(key).is_none_or(|values| values.len() <= 1))
}

fn collect_cluster_keys(nodes: &[&Node]) -> BTreeMap<String, Vec<String>> {
    let mut keys = BTreeMap::<String, BTreeSet<String>>::new();
    for node in nodes {
        for (namespace, values) in &node.keys {
            keys.entry(namespace.clone())
                .or_default()
                .extend(values.iter().cloned());
        }
    }
    keys.into_iter()
        .map(|(namespace, values)| (namespace, values.into_iter().collect()))
        .collect()
}

fn value_to_key_value(key: &str, value: Value) -> Option<(String, String)> {
    match value {
        Value::Null => None,
        Value::String(value) => {
            let value = ascii_trim(&value);
            (!value.is_empty()).then(|| (key.to_string(), value.to_string()))
        }
        value => serde_json::to_string(&value)
            .ok()
            .map(|serialized| (key.to_string(), serialized)),
    }
}

fn ordered_pair(left: &str, right: &str) -> (String, String) {
    if left <= right {
        (left.to_string(), right.to_string())
    } else {
        (right.to_string(), left.to_string())
    }
}

fn cluster_id(member_keys: &[String]) -> String {
    let mut bytes = Vec::new();
    for key in member_keys {
        bytes.extend_from_slice(key.as_bytes());
        bytes.push(0xff);
    }
    format!("cluster:{}", hash_bytes(&bytes))
}

fn absolute_session_path(path: &Path) -> Result<PathBuf, Refusal> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|current| current.join(path))
            .map_err(|error| {
                solve_refusal(
                    format!(
                        "Unable to resolve session path '{}': {error}",
                        path.display()
                    ),
                    json!({"path": path.display().to_string(), "writes_performed": false}),
                    "Use an accessible session work directory, then rerun solve",
                )
            })
    }
}

fn solve_refusal(
    message: impl Into<String>,
    detail: Value,
    next_command: impl Into<String>,
) -> Refusal {
    Refusal {
        code: RefusalCode::EEntityArtifactContract,
        message: message.into(),
        detail,
        next_command: Some(next_command.into()),
    }
}

fn ascii_trim(value: &str) -> &str {
    value.trim_matches(|character: char| character.is_ascii_whitespace())
}

#[cfg(test)]
mod tests {
    use super::{
        CommitPlanContext, EdgeFacts, EdgeTier, RegistryRow, SessionCommitPlan, SessionRules,
        SessionSolveArtifact, SessionSolveCluster, SessionSolveInputs, SessionSolveRegistry,
        SessionSolveSummary, TIER_A_TYPES, TIER_B_TYPES, build_commit_plan, canonical_key_value,
        classify_unit_evidence, commit_skip_reasons, exactly_one_authoritative_value,
        generated_pending_id_for_many, has_positive_distinct, key_values, memory_key_for_target,
        nodes_are_related, ordered_pair, tier_for,
    };
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn pending_review_matches_one_record_and_uses_the_lowest_escrow_id() {
        let record = |escrow_id: &str, surfaces: &[&str]| super::PendingClusterRecord {
            escrow_id: escrow_id.to_owned(),
            surfaces: surfaces
                .iter()
                .map(|surface| (*surface).to_owned())
                .collect(),
            ..Default::default()
        };
        let pending = [
            record("OE-Z", &["Alpha", "Beta", "Alpha"]),
            record("OE-B", &["key:alpha", "key:beta"]),
            record("OE-A", &["Alpha", "key:beta"]),
            record("OE-0", &["Alpha"]),
            record("OE-0", &["Beta"]),
            record("OE-X", &["Gamma", "key:delta"]),
        ];
        let index = super::PendingReviewIndex::new(&pending);
        assert_eq!(
            index.for_pair(("key:alpha", "key:beta"), Some(("Alpha", "Beta"))),
            Some("OE-B")
        );
        assert_eq!(
            index.for_pair(("unseen:a", "unseen:b"), Some(("Alpha", "Beta"))),
            Some("OE-Z")
        );
        assert_eq!(
            index.for_pair(("key:gamma", "key:delta"), Some(("Gamma", "Delta"))),
            None
        );
        assert_eq!(
            index.for_pair(("key:alpha", "key:beta"), None),
            Some("OE-B")
        );
    }

    fn rules() -> SessionRules {
        SessionRules {
            version: "canon.entity.session.rules.v1".to_string(),
            key_rules: BTreeMap::from([
                (
                    "cik".to_string(),
                    super::rules::KeyRule {
                        authoritative: true,
                        single_valued: true,
                        unless_shared_key: None,
                    },
                ),
                (
                    "lei".to_string(),
                    super::rules::KeyRule {
                        authoritative: true,
                        single_valued: true,
                        unless_shared_key: None,
                    },
                ),
            ]),
            authoritative_keys: vec!["cik".to_string(), "lei".to_string()],
            role_relations: BTreeMap::new(),
            commit_key_namespaces: Vec::new(),
            tier_a_types: TIER_A_TYPES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            tier_b_types: TIER_B_TYPES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            min_distinct_evidence_types: 2,
            min_distinct_lineages: 2,
            tier_b_alternatives: vec![super::rules::TierBAlternative {
                required_evidence_types: Vec::new(),
                min_evidence_types: 2,
                min_independent_origins: 2,
            }],
            required_evidence_types: Vec::new(),
            mint_when_authoritative_key: true,
            split_shared_names: false,
            allow_multi_valued_authoritative_keys: Vec::new(),
            mint_when_min_lineages: None,
            exclude_surface_patterns: Vec::new(),
            max_cluster_surfaces: 50,
            incumbent_attach_steps: Vec::new(),
        }
    }

    fn facts(types: &[&str], lineages: &[&str]) -> EdgeFacts {
        EdgeFacts {
            positive: true,
            evidence_types: types.iter().map(|value| (*value).to_string()).collect(),
            tier_b_origins: lineages
                .iter()
                .map(|value| BTreeSet::from([(*value).to_string()]))
                .collect(),
            authoritative_same_key: types.contains(&"same_key"),
            ..EdgeFacts::default()
        }
    }

    #[test]
    fn required_kinds_and_trade_names_use_the_same_predicates_as_tiering() {
        let mut rules = rules();
        let mut edge = facts(&["name_equivalent"], &["a"]);
        let branch = &mut rules.tier_b_alternatives[0];
        branch.min_evidence_types = 1;
        branch.min_independent_origins = 1;
        branch.required_evidence_types = vec!["same_slot".into()];
        let gap = super::EvidenceRequirements::for_edge(&edge, &rules);
        assert_eq!(gap.needed_kinds(), ["same_slot"]);
        assert_eq!(tier_for(&edge, &rules), Some(EdgeTier::C));
        rules.tier_b_alternatives[0].required_evidence_types.clear();
        edge.trade_name = true;
        assert_eq!(tier_for(&edge, &rules), Some(EdgeTier::C));
        edge.ordinary_name_equivalent = true;
        assert_eq!(tier_for(&edge, &rules), Some(EdgeTier::B));
    }

    #[test]
    fn rule_tiering_requires_distinct_types_and_lineages() {
        let rules = rules();
        assert_eq!(
            tier_for(&facts(&["same_key"], &["a"]), &rules),
            Some(EdgeTier::A)
        );
        assert_eq!(
            tier_for(
                &facts(&["same_slot", "name_equivalent"], &["a", "b"]),
                &rules
            ),
            Some(EdgeTier::B)
        );
        assert_eq!(
            tier_for(&facts(&["same_slot", "name_equivalent"], &["a"]), &rules),
            Some(EdgeTier::C)
        );
        assert_eq!(
            tier_for(&facts(&["same_slot"], &["a", "b"]), &rules),
            Some(EdgeTier::C)
        );
        assert_eq!(tier_for(&facts(&[], &[]), &rules), None);
    }

    #[test]
    fn positive_distinct_edges_are_retained_for_contradiction_evaluation() {
        assert!(has_positive_distinct(&facts(
            &["same_slot", "distinct"],
            &["lineage-a"]
        )));
        assert!(!has_positive_distinct(&facts(
            &["distinct"],
            &["lineage-a"]
        )));
        assert!(!has_positive_distinct(&facts(
            &["same_slot"],
            &["lineage-a"]
        )));
    }

    #[test]
    fn registry_relation_pair_suppresses_only_matching_incumbents() {
        let left = super::Node {
            surface: "Alpha".to_string(),
            observation_ids: BTreeSet::new(),
            keys: BTreeMap::new(),
            observed_keys: BTreeMap::new(),
            incumbent_key_conflicts: BTreeSet::new(),
            incumbent_canonical_id: Some("ORG-001".to_string()),
        };
        let right = super::Node {
            surface: "Beta".to_string(),
            observation_ids: BTreeSet::new(),
            keys: BTreeMap::new(),
            observed_keys: BTreeMap::new(),
            incumbent_key_conflicts: BTreeSet::new(),
            incumbent_canonical_id: Some("ORG-002".to_string()),
        };
        let related = BTreeSet::from([(String::from("ORG-001"), String::from("ORG-002"))]);

        assert!(nodes_are_related(Some(&left), Some(&right), &related));
        assert!(!nodes_are_related(
            Some(&left),
            Some(&right),
            &BTreeSet::new()
        ));
        assert!(!nodes_are_related(None, Some(&right), &related));
    }

    #[test]
    fn exactly_one_authoritative_value_is_required_for_single_keyed_acceptance() {
        let mut node = super::Node {
            surface: "Solo".to_string(),
            observation_ids: BTreeSet::from(["obs".to_string()]),
            keys: std::collections::BTreeMap::from([(
                "cik".to_string(),
                BTreeSet::from(["555".to_string()]),
            )]),
            observed_keys: std::collections::BTreeMap::from([(
                "cik".to_string(),
                BTreeSet::from(["555".to_string()]),
            )]),
            incumbent_key_conflicts: BTreeSet::new(),
            incumbent_canonical_id: None,
        };
        assert!(exactly_one_authoritative_value(&node, &rules()));
        node.keys
            .insert("lei".to_string(), BTreeSet::from(["LEI".to_string()]));
        assert!(!exactly_one_authoritative_value(&node, &rules()));
    }

    #[test]
    fn incumbent_endpoint_keys_do_not_create_a_key_conflict() {
        let endpoint_a = super::Node {
            surface: "Medline Borrower, LP".to_string(),
            observation_ids: BTreeSet::new(),
            keys: BTreeMap::from([("cik".to_string(), BTreeSet::from(["111".to_string()]))]),
            observed_keys: BTreeMap::new(),
            incumbent_key_conflicts: BTreeSet::new(),
            incumbent_canonical_id: Some("ORG-001".to_string()),
        };
        let endpoint_b = super::Node {
            surface: "Other Holdings, Inc".to_string(),
            observation_ids: BTreeSet::new(),
            keys: BTreeMap::from([("cik".to_string(), BTreeSet::from(["222".to_string()]))]),
            observed_keys: BTreeMap::new(),
            incumbent_key_conflicts: BTreeSet::new(),
            incumbent_canonical_id: Some("ORG-002".to_string()),
        };

        let checks = super::key_conflict::Checks {
            rules: &rules(),
            observations: &BTreeMap::new(),
            incumbents: &Default::default(),
        };
        assert!(!checks.conflict(&[&endpoint_a, &endpoint_b]));
    }

    #[test]
    fn registry_and_observation_cik_forms_share_canonical_key() {
        let registry = key_values(&[RegistryRow {
            rule_id: "SESSION_KEY_CIK".to_string(),
            input: "222".to_string(),
        }]);
        let observation = canonical_key_value("cik", "0000000222").expect("valid CIK");

        assert_eq!(observation, "222");
        assert!(
            registry
                .get("cik")
                .is_some_and(|values| values.contains(&observation))
        );
    }

    #[test]
    fn registry_memory_key_forms_are_canonical_and_distinct() {
        let alpha = json!({
            "obs_id": "alpha-1",
            "surface": "Alpha Holdings",
            "keys": {"cik": "0000000222"}
        });
        let beta = json!({
            "obs_id": "beta-1",
            "surface": "Beta Holdings",
            "keys": {}
        });
        assert_eq!(
            memory_key_for_target("alpha-1", Some(&alpha), |_| false),
            "cik:222"
        );
        assert_eq!(
            memory_key_for_target("beta-1", Some(&beta), |_| false),
            "surface:Beta Holdings"
        );
        assert_eq!(
            memory_key_for_target("registry:ORG-001", None, |_| false),
            "registry:ORG-001"
        );
        // An ambiguous value never names a side.
        assert_eq!(
            memory_key_for_target("alpha-1", Some(&alpha), |key| key == "cik:222"),
            "surface:Alpha Holdings"
        );
    }

    #[test]
    fn registry_memory_pair_and_pending_ids_are_order_independent() {
        assert_eq!(
            ordered_pair("surface:Beta", "surface:Alpha"),
            ("surface:Alpha".to_string(), "surface:Beta".to_string())
        );
        assert_eq!(
            generated_pending_id_for_many(&["Beta".to_string(), "Alpha".to_string()]),
            generated_pending_id_for_many(&["Alpha".to_string(), "Beta".to_string()])
        );
    }

    #[test]
    fn commit_plan_sorts_clusters_and_skips_non_accepted_outcomes() {
        let artifact = SessionSolveArtifact {
            version: "canon.entity.session.solve.v1".to_string(),
            inputs: SessionSolveInputs {
                observations_generation: "obs-generation".to_string(),
                evidence_generation: None,
                rules_hash: "rules-hash".to_string(),
                registry: SessionSolveRegistry {
                    id: "organisations".to_string(),
                    version: "0.0.0".to_string(),
                    snapshot_hash: "registry-hash".to_string(),
                    escrow_snapshot_hash: String::new(),
                },
            },
            authoritative_keys: vec!["cik".to_string()],
            commit_key_namespaces: Vec::new(),
            summary: SessionSolveSummary::default(),
            clusters: vec![
                SessionSolveCluster {
                    cluster_id: "cluster-z".to_string(),
                    outcome: "accepted".to_string(),
                    tier: Some("B".to_string()),
                    surfaces: vec!["Zeta Corporation".to_string(), "Zeta Corp".to_string()],
                    observation_count: 2,
                    keys: BTreeMap::from([(String::from("cik"), vec![String::from("222")])]),
                    incumbent_canonical_id: None,
                    accepting_evidence_ids: vec!["evidence-z".to_string()],
                    reason: "tier B".to_string(),
                    conflict_reasons: Vec::new(),
                },
                SessionSolveCluster {
                    cluster_id: "cluster-a".to_string(),
                    outcome: "accepted".to_string(),
                    tier: Some("A".to_string()),
                    surfaces: vec!["Acme Holdings".to_string()],
                    observation_count: 1,
                    keys: BTreeMap::from([(String::from("cik"), vec![String::from("111")])]),
                    incumbent_canonical_id: None,
                    accepting_evidence_ids: vec!["evidence-a".to_string()],
                    reason: "tier A".to_string(),
                    conflict_reasons: Vec::new(),
                },
                SessionSolveCluster {
                    cluster_id: "cluster-r".to_string(),
                    outcome: "review".to_string(),
                    tier: None,
                    surfaces: vec!["Review Only".to_string()],
                    observation_count: 1,
                    keys: BTreeMap::new(),
                    incumbent_canonical_id: None,
                    accepting_evidence_ids: Vec::new(),
                    reason: "insufficient evidence".to_string(),
                    conflict_reasons: Vec::new(),
                },
            ],
            review: Vec::new(),
            relations: Vec::new(),
            suppressed_relation_evidence_ids: BTreeSet::new(),
            contradictions: Vec::new(),
            standalone_count: 0,
            dangling_evidence_count: 0,
            derived_evidence: Vec::new(),
            relationship_discovery: None,
            scoped_aliases: Vec::new(),
            units: Vec::new(),
            shared_names: Vec::new(),
            ambiguous_keys: Vec::new(),
            key_pairings: Default::default(),
        };

        let plan = build_commit_plan(
            &artifact,
            CommitPlanContext {
                entity_kind: "organisation",
                alias_file: "aliases.json",
                key_file: None,
                canonical_type: "organisation",
                session_id: "session-id",
                solve_hash: "solve-hash",
                registry_version: "0.0.0",
                observation_values: &BTreeMap::new(),
                kind_order: &["organisation"],
                committed_ids: &BTreeMap::new(),
            },
        )
        .expect("commit plan");
        let SessionCommitPlan {
            entries,
            skipped,
            relations,
        } = plan;
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.cluster_id.as_str())
                .collect::<Vec<_>>(),
            vec!["cluster-a", "cluster-z"]
        );
        assert_eq!(entries[0].tier, "A");
        assert_eq!(entries[0].aliases[0].input, "Acme Holdings");
        assert_eq!(entries[0].aliases[0].rule_id, "SESSION_TIER_A");
        assert_eq!(entries[0].aliases[1].input, "111");
        assert_eq!(entries[0].aliases[1].rule_id, "SESSION_KEY_CIK");
        assert_eq!(entries[0].aliases[1].alias_file, "keys.cik.json");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].cluster_id, "cluster-r");
        assert_eq!(skipped[0].reason, "review");
        assert!(relations.is_empty());
        assert!(entries[0].session_authority.is_some());
        assert!(entries[0].closure.is_some());
    }

    #[test]
    fn commit_plan_writes_no_alias_for_an_ambiguous_value() {
        let cluster = SessionSolveCluster {
            cluster_id: "cluster-a".to_string(),
            outcome: "accepted".to_string(),
            tier: Some("A".to_string()),
            // Solve strips the value from a split side's keys; commit must
            // hold even for an artifact that still lists it.
            surfaces: vec!["Acme Holdings".to_string(), "111".to_string()],
            observation_count: 2,
            keys: BTreeMap::from([(
                String::from("cik"),
                vec![String::from("111"), String::from("222")],
            )]),
            incumbent_canonical_id: None,
            accepting_evidence_ids: Vec::new(),
            reason: "tier_a".to_string(),
            conflict_reasons: Vec::new(),
        };
        let artifact = SessionSolveArtifact {
            version: "canon.entity.session.solve.v1".to_string(),
            inputs: SessionSolveInputs {
                observations_generation: "obs-generation".to_string(),
                evidence_generation: None,
                rules_hash: "rules-hash".to_string(),
                registry: SessionSolveRegistry {
                    id: "organisations".to_string(),
                    version: "0.0.0".to_string(),
                    snapshot_hash: "registry-hash".to_string(),
                    escrow_snapshot_hash: String::new(),
                },
            },
            authoritative_keys: vec!["cik".to_string()],
            commit_key_namespaces: Vec::new(),
            summary: SessionSolveSummary::default(),
            clusters: vec![cluster],
            review: Vec::new(),
            relations: Vec::new(),
            suppressed_relation_evidence_ids: BTreeSet::new(),
            contradictions: Vec::new(),
            standalone_count: 0,
            dangling_evidence_count: 0,
            derived_evidence: Vec::new(),
            relationship_discovery: None,
            scoped_aliases: Vec::new(),
            units: Vec::new(),
            shared_names: Vec::new(),
            key_pairings: Default::default(),
            ambiguous_keys: vec![super::SessionSolveAmbiguousKey {
                entity_type: "organisation".to_string(),
                namespace: "cik".to_string(),
                value: "111".to_string(),
                surfaces: Vec::new(),
                decided_by: vec!["human:reviewer".to_string()],
                evidence_ids: Vec::new(),
            }],
        };
        let plan = build_commit_plan(
            &artifact,
            CommitPlanContext {
                entity_kind: "organisation",
                alias_file: "aliases.json",
                key_file: None,
                canonical_type: "organisation",
                session_id: "session-id",
                solve_hash: "solve-hash",
                registry_version: "0.0.0",
                observation_values: &BTreeMap::new(),
                kind_order: &["organisation"],
                committed_ids: &BTreeMap::new(),
            },
        )
        .expect("commit plan");
        assert_eq!(
            plan.entries[0]
                .aliases
                .iter()
                .map(|alias| alias.input.as_str())
                .collect::<Vec<_>>(),
            ["Acme Holdings", "222"]
        );
    }

    #[test]
    fn commit_plan_reports_both_incumbent_and_key_conflicts() {
        let cluster = SessionSolveCluster {
            cluster_id: "cluster-conflict".to_string(),
            outcome: "contradiction".to_string(),
            tier: None,
            surfaces: vec![
                "Medline Borrower, LP".to_string(),
                "Medline Wrong".to_string(),
            ],
            observation_count: 2,
            keys: BTreeMap::from([(
                String::from("cik"),
                vec![String::from("111"), String::from("222")],
            )]),
            incumbent_canonical_id: None,
            accepting_evidence_ids: Vec::new(),
            reason: "incumbent_conflict".to_string(),
            conflict_reasons: vec!["incumbent_conflict".to_string(), "key_conflict".to_string()],
        };

        assert_eq!(
            commit_skip_reasons(&cluster),
            vec!["incumbent_conflict", "key_conflict"]
        );
    }

    #[test]
    fn incumbent_bridge_remains_a_generic_contradiction() {
        let cluster = SessionSolveCluster {
            cluster_id: "cluster-bridge".to_string(),
            outcome: "contradiction".to_string(),
            tier: None,
            surfaces: vec!["Shared Alias".to_string()],
            observation_count: 1,
            keys: BTreeMap::from([(
                String::from("cik"),
                vec![String::from("111"), String::from("222")],
            )]),
            incumbent_canonical_id: None,
            accepting_evidence_ids: Vec::new(),
            reason: "incumbent_conflict".to_string(),
            conflict_reasons: vec!["incumbent_conflict".to_string()],
        };

        assert_eq!(
            commit_skip_reasons(&cluster),
            vec!["contradiction"],
            "stored keys from two incumbent endpoints must not become a key conflict"
        );
    }

    #[test]
    fn a_unit_needs_a_pattern_a_cited_relation_or_a_distinct_key() {
        assert_eq!(
            classify_unit_evidence(true, false, false),
            Some("surface_pattern")
        );
        assert_eq!(
            classify_unit_evidence(false, true, false),
            Some("asserted_relation")
        );
        assert_eq!(
            classify_unit_evidence(false, false, true),
            Some("distinct_key")
        );
        // Precedence when more than one holds.
        assert_eq!(
            classify_unit_evidence(true, true, true),
            Some("surface_pattern")
        );
        // Role, similarity and shared tokens are not inputs: with none of the
        // three there is no unit.
        assert_eq!(classify_unit_evidence(false, false, false), None);
    }

    #[test]
    fn rule_tables_allow_every_place_type_and_the_solver_treats_place_vetoes_as_hard() {
        for kind in super::place::PLACE_TIER_A_TYPES {
            assert!(
                TIER_A_TYPES.contains(kind),
                "{kind} must be tier A eligible"
            );
        }
        for kind in super::place::PLACE_TIER_B_TYPES {
            assert!(
                TIER_B_TYPES.contains(kind),
                "{kind} must be tier B eligible"
            );
        }
        for kind in super::place::PLACE_VETO_TYPES {
            assert!(super::DISTINCT_TYPES.contains(kind), "{kind} must be hard");
            assert!(!super::is_positive_type(kind), "{kind} is never support");
        }
        assert!(super::is_positive_type("same_apn"));
        assert!(super::is_positive_type("footprint_overlap"));
    }

    fn cross_grain_relation(subject: &str, object: &str) -> super::SessionSolveRelation {
        super::SessionSolveRelation {
            left_surface: "left".to_string(),
            right_surface: "right".to_string(),
            subject_surface: "left".to_string(),
            object_surface: "right".to_string(),
            relation: "part_of".to_string(),
            evidence_ids: Vec::new(),
            subject_entity_type: subject.to_string(),
            object_entity_type: object.to_string(),
            object_external_id: None,
            valid_time: crate::temporal::relation::TimeInterval::default(),
            declared_role: false,
        }
    }

    fn context_for<'a>(
        kind: &'a str,
        order: &'a [&'a str],
        ids: &'a BTreeMap<String, String>,
        observations: &'a BTreeMap<String, Vec<serde_json::Value>>,
    ) -> CommitPlanContext<'a> {
        CommitPlanContext {
            entity_kind: kind,
            alias_file: "aliases.json",
            key_file: None,
            canonical_type: kind,
            session_id: "session-id",
            solve_hash: "solve-hash",
            registry_version: "0.0.0",
            observation_values: observations,
            kind_order: order,
            committed_ids: ids,
        }
    }

    #[test]
    fn a_relation_between_two_grains_is_written_by_the_kind_that_commits_later() {
        let order = ["building", "parcel", "unit"];
        let ids = BTreeMap::new();
        let observations = BTreeMap::new();
        // building located_on parcel: parcel commits later than building.
        let located_on = cross_grain_relation("building", "parcel");
        assert!(!super::relation_belongs_to_kind(
            &located_on,
            &context_for("building", &order, &ids, &observations)
        ));
        assert!(super::relation_belongs_to_kind(
            &located_on,
            &context_for("parcel", &order, &ids, &observations)
        ));
        // unit part_of building: unit commits later than building.
        let part_of = cross_grain_relation("unit", "building");
        assert!(super::relation_belongs_to_kind(
            &part_of,
            &context_for("unit", &order, &ids, &observations)
        ));
        assert!(!super::relation_belongs_to_kind(
            &part_of,
            &context_for("building", &order, &ids, &observations)
        ));
        // Exactly one kind writes it, whatever the kind order.
        let reversed = ["unit", "parcel", "building"];
        let writers = ["building", "parcel", "unit"]
            .into_iter()
            .filter(|kind| {
                super::relation_belongs_to_kind(
                    &located_on,
                    &context_for(kind, &reversed, &ids, &observations),
                )
            })
            .count();
        assert_eq!(writers, 1);
    }

    #[test]
    fn a_relation_between_non_place_kinds_keeps_the_subject_kind_rule() {
        let order = ["organisation", "person"];
        let ids = BTreeMap::new();
        let observations = BTreeMap::new();
        let relation = cross_grain_relation("person", "organisation");
        assert!(super::relation_belongs_to_kind(
            &relation,
            &context_for("person", &order, &ids, &observations)
        ));
        assert!(!super::relation_belongs_to_kind(
            &relation,
            &context_for("organisation", &order, &ids, &observations)
        ));
    }
}
