//! Solve-stage budget contracts.
//!
//! Full signed-graph solving is implemented by later ENT-P07 beads. This module
//! owns the stage-local budget decision for oversized components so callers
//! either get an explicit bounded abstention or a structured refusal.

use crate::Refusal;
use crate::entity::{
    budget::{BudgetEnforcement, BudgetLimit, BudgetStage, find_budget_policy},
    contracts::{
        CANON_ENTITY_BLOCK_VERSION_V1, CANON_ENTITY_EVIDENCE_VERSION_V1,
        CANON_ENTITY_SOLVE_VERSION_V1, EntityArtifactMetadata, EntityArtifactReference,
        EntityDeterministicSummary,
    },
    edge::EdgeEvidenceHit,
    error::EntityRefusalKind,
    graph::{CannotLinkEvidenceEdge, EntityEvidenceGraph, SignedEvidenceEdge},
    score::{ScoreLane, ScoreUnits},
};
use crate::witness;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub const CANON_ENTITY_ALIAS_PROPOSAL_VERSION: &str = "canon_entity_alias_proposal.v0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveOversizedComponentPolicy {
    BoundedAbstention,
    Refuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveBudgetConfig {
    pub max_component_size: u64,
    pub oversized_component_policy: SolveOversizedComponentPolicy,
}

impl SolveBudgetConfig {
    pub const fn bounded_abstention(max_component_size: u64) -> Self {
        Self {
            max_component_size,
            oversized_component_policy: SolveOversizedComponentPolicy::BoundedAbstention,
        }
    }

    pub const fn refuse(max_component_size: u64) -> Self {
        Self {
            max_component_size,
            oversized_component_policy: SolveOversizedComponentPolicy::Refuse,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveComponentBudgetInput {
    pub component_id: String,
    pub surface_ids: Vec<String>,
}

impl SolveComponentBudgetInput {
    pub fn new(component_id: impl Into<String>, surface_ids: Vec<String>) -> Self {
        Self {
            component_id: component_id.into(),
            surface_ids,
        }
    }

    pub fn observed_size(&self) -> u64 {
        u64::try_from(self.surface_ids.len()).expect("component size fits u64")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveBudgetAction {
    Solve,
    Abstain,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveBudgetComponentDecision {
    pub component_id: String,
    pub action: SolveBudgetAction,
    pub policy_id: String,
    pub enforcement: BudgetEnforcement,
    pub observed: u64,
    pub configured: u64,
    pub surface_ids: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveBudgetReport {
    pub policy_id: String,
    pub enforcement: BudgetEnforcement,
    pub configured: u64,
    pub summary: BTreeMap<String, u64>,
    pub components: Vec<SolveBudgetComponentDecision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveComponentAction {
    AutoMergeCandidate,
    Review,
    Contradiction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveEvidenceCut {
    pub left_surface_id: String,
    pub right_surface_id: String,
    pub score_units: ScoreUnits,
    pub evidence_count: u64,
    pub evidence_reason_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_hits: Vec<SolveEvidenceCutHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveEvidenceCutHit {
    pub lane: ScoreLane,
    pub namespace: String,
    pub operator_id: String,
    pub reason_code: String,
    pub score_units: ScoreUnits,
    pub hard_cannot_link: bool,
    pub explanation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveCannotLinkViolation {
    pub left_surface_id: String,
    pub right_surface_id: String,
    pub score_units: ScoreUnits,
    pub hard_cannot_link: bool,
    pub evidence_count: u64,
    pub evidence_reason_codes: Vec<String>,
    pub evidence_operator_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveComponentConstraintDecision {
    pub component_id: String,
    pub action: SolveComponentAction,
    pub reason: String,
    pub surface_ids: Vec<String>,
    pub support_edge_count: u64,
    pub hard_cannot_link_violations: Vec<SolveCannotLinkViolation>,
    pub soft_anti_merge_warnings: Vec<SolveCannotLinkViolation>,
    pub strongest_positive_cut: Option<SolveEvidenceCut>,
    pub strongest_negative_cut: Option<SolveEvidenceCut>,
    pub raw_support_score_units: ScoreUnits,
    pub adjusted_support_score_units: ScoreUnits,
    pub review_priority_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveComponentConstraintReport {
    pub summary: BTreeMap<String, u64>,
    pub components: Vec<SolveComponentConstraintDecision>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveNewIdPolicy {
    DelegateToPromotion,
    EscrowOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveReconciliationConfig {
    pub minimum_adjusted_support_units: ScoreUnits,
    pub new_id_policy: SolveNewIdPolicy,
}

impl SolveReconciliationConfig {
    pub const fn delegate_new_ids(minimum_adjusted_support_units: ScoreUnits) -> Self {
        Self {
            minimum_adjusted_support_units,
            new_id_policy: SolveNewIdPolicy::DelegateToPromotion,
        }
    }

    pub const fn escrow_only(minimum_adjusted_support_units: ScoreUnits) -> Self {
        Self {
            minimum_adjusted_support_units,
            new_id_policy: SolveNewIdPolicy::EscrowOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveReconciliationState {
    ResolvedExisting,
    PromotableNew,
    Escrow,
    Conflict,
    Contradiction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveReconciliationDecision {
    pub component_id: String,
    pub state: SolveReconciliationState,
    pub reason: String,
    pub surface_ids: Vec<String>,
    pub incumbent_canonical_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    pub constraint_action: SolveComponentAction,
    pub support_score_units: ScoreUnits,
    pub adjusted_support_score_units: ScoreUnits,
    pub hard_cannot_link_count: u64,
    pub soft_anti_merge_warning_count: u64,
    pub review_priority_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveReconciliationReport {
    pub summary: BTreeMap<String, u64>,
    pub decisions: Vec<SolveReconciliationDecision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveSurfaceProvenance {
    pub surface_id: String,
    pub row_count: u64,
    pub deal_count: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SolveAliasProposalSurfaceStatus {
    Resolved,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveAliasProposalSurface {
    pub surface_id: String,
    pub exact_lookup_status: SolveAliasProposalSurfaceStatus,
    pub raw_variants: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveAliasProposal {
    pub version: String,
    pub proposal_id: String,
    pub content_hash: String,
    pub input: String,
    pub canonical_id: String,
    pub canonical_type: String,
    pub rule_id: String,
    pub component_id: String,
    pub source_surface_ids: Vec<String>,
    pub allowed_actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveComponentDiagnostics {
    pub component_id: String,
    pub state: SolveReconciliationState,
    pub reason: String,
    pub surface_ids: Vec<String>,
    pub support_score_units: ScoreUnits,
    pub adjusted_support_score_units: ScoreUnits,
    pub negative_score_units: ScoreUnits,
    pub score_margin_units: ScoreUnits,
    pub strongest_positive_cut: Option<SolveEvidenceCut>,
    pub strongest_negative_cut: Option<SolveEvidenceCut>,
    pub affected_rows: u64,
    pub affected_deals: u64,
    pub review_priority_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveReviewGroupSeed {
    pub review_group_id: String,
    pub ambiguity_key: String,
    pub component_id: String,
    pub state: SolveReconciliationState,
    pub priority_reasons: Vec<String>,
    pub affected_rows: u64,
    pub affected_deals: u64,
    pub surface_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveDiagnosticsReport {
    pub summary: BTreeMap<String, u64>,
    pub components: Vec<SolveComponentDiagnostics>,
    pub review_group_seeds: Vec<SolveReviewGroupSeed>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SolveArtifactRequest {
    pub metadata: EntityArtifactMetadata,
    pub graph: EntityEvidenceGraph,
    pub config: SolveReconciliationConfig,
    pub provenance: Vec<SolveSurfaceProvenance>,
    pub decision_ledger_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntitySolveStageRequest<'a> {
    pub rows: &'a Path,
    pub profile: &'a str,
    pub strategy: &'a Path,
    pub evidence: &'a Path,
    pub registry: &'a Path,
    pub work_dir: &'a Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitySolveStageOutput {
    pub artifact: SolveArtifact,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveEntityRecord {
    pub component_id: String,
    pub state: SolveReconciliationState,
    pub reason: String,
    pub surface_ids: Vec<String>,
    pub incumbent_canonical_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    pub support_score_units: ScoreUnits,
    pub adjusted_support_score_units: ScoreUnits,
    pub hard_cannot_link_count: u64,
    pub soft_anti_merge_warning_count: u64,
    pub review_priority_reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveArtifact {
    pub version: String,
    pub artifact_content_hash: String,
    pub metadata: EntityArtifactMetadata,
    pub summary: EntityDeterministicSummary,
    pub upstream_artifacts: Vec<EntityArtifactReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub promotable_aliases: Vec<SolveAliasProposal>,
    pub entities: Vec<SolveEntityRecord>,
    pub review_groups: Vec<SolveReviewGroupSeed>,
    pub diagnostics: SolveDiagnosticsReport,
    pub decision_ledger_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_acceptance: Option<super::promotion_policy::PolicyAcceptance>,
}

pub fn build_solve_artifact_contract(
    request: SolveArtifactRequest,
) -> Result<SolveArtifact, Refusal> {
    build_solve_artifact_contract_with_alias_proposals(request, Vec::new())
}

pub fn build_solve_artifact_contract_with_alias_proposals(
    request: SolveArtifactRequest,
    alias_proposal_surfaces: Vec<SolveAliasProposalSurface>,
) -> Result<SolveArtifact, Refusal> {
    validate_solve_metadata(&request.metadata)?;
    if request.decision_ledger_path.trim().is_empty() {
        return Err(solve_artifact_refusal(
            "Solve artifact decision ledger path is required",
            json!({
                "stage": "solve",
                "field": "decision_ledger_path",
                "writes_performed": false
            }),
        ));
    }

    let upstream_artifacts = required_solve_upstream_artifacts(&request.metadata)?;
    let diagnostics = build_solve_diagnostics(&request.graph, request.config, &request.provenance);
    let reconciliation = reconcile_signed_graph_components(&request.graph, request.config);
    let entities = solve_entity_records(reconciliation.decisions);
    let promotable_aliases = solve_alias_proposals(
        &entities,
        &alias_proposal_surfaces,
        &request.metadata.profile.canonical_type,
    )?;
    let summary = solve_artifact_summary(&entities, &diagnostics, &promotable_aliases);
    let mut metadata = request.metadata;
    metadata.artifact_content_hash.clear();
    metadata.upstream_artifacts = upstream_artifacts.clone();

    let mut artifact = SolveArtifact {
        version: CANON_ENTITY_SOLVE_VERSION_V1.to_string(),
        artifact_content_hash: String::new(),
        metadata,
        summary,
        upstream_artifacts,
        promotable_aliases,
        entities,
        review_groups: diagnostics.review_group_seeds.clone(),
        diagnostics,
        decision_ledger_path: request.decision_ledger_path,
        policy_acceptance: None,
    };
    artifact.artifact_content_hash = hash_solve_artifact_without_self(&artifact)?;
    artifact.metadata.artifact_content_hash = artifact.artifact_content_hash.clone();
    Ok(artifact)
}

pub fn validate_solve_artifact_contract(artifact: &SolveArtifact) -> Result<(), Refusal> {
    validate_solve_artifact_contract_inner(artifact, true)
}

pub fn validate_solve_artifact_envelope_contract(artifact: &SolveArtifact) -> Result<(), Refusal> {
    validate_solve_artifact_contract_inner(artifact, false)
}

fn validate_solve_artifact_contract_inner(
    artifact: &SolveArtifact,
    validate_typed_self_hash: bool,
) -> Result<(), Refusal> {
    if artifact.version != CANON_ENTITY_SOLVE_VERSION_V1 {
        return Err(solve_artifact_refusal(
            "Solve artifact has the wrong contract version",
            json!({
                "stage": "solve",
                "reason": "wrong_version",
                "expected": CANON_ENTITY_SOLVE_VERSION_V1,
                "actual": artifact.version
            }),
        ));
    }
    validate_solve_metadata(&artifact.metadata)?;
    required_solve_upstream_artifacts(&artifact.metadata)?;
    if artifact.upstream_artifacts != artifact.metadata.upstream_artifacts {
        return Err(solve_artifact_refusal(
            "Solve artifact upstream references must match metadata",
            json!({
                "stage": "solve",
                "field": "upstream_artifacts",
                "writes_performed": false
            }),
        ));
    }
    if artifact.metadata.artifact_content_hash != artifact.artifact_content_hash {
        return Err(solve_artifact_refusal(
            "Solve artifact metadata hash does not match artifact hash",
            json!({
                "stage": "solve",
                "field": "metadata.artifact_content_hash",
                "expected": artifact.artifact_content_hash,
                "actual": artifact.metadata.artifact_content_hash,
                "writes_performed": false
            }),
        ));
    }
    if validate_typed_self_hash {
        let expected_artifact_hash = hash_solve_artifact_without_self(artifact)?;
        if artifact.artifact_content_hash != expected_artifact_hash {
            return Err(solve_artifact_refusal(
                "Solve artifact content hash does not match canonical bytes",
                json!({
                    "stage": "solve",
                    "field": "artifact_content_hash",
                    "expected": expected_artifact_hash,
                    "actual": artifact.artifact_content_hash,
                    "writes_performed": false
                }),
            ));
        }
    }
    validate_review_groups_reference_entities(artifact)?;
    validate_solve_alias_proposals(artifact)?;
    Ok(())
}

pub(crate) fn apply_solve_promotion_policy(
    artifact: &mut SolveArtifact,
    document: String,
    edges: &[crate::entity::edge::EdgeEvidenceRecord],
    surfaces: &[SolveAliasProposalSurface],
    human_overrides: &[serde_json::Value],
) -> Result<(), Refusal> {
    let Some(acceptance) =
        super::promotion_policy::apply_policy(artifact, document, edges, human_overrides)?
    else {
        return Ok(());
    };
    let accepted: BTreeSet<_> = acceptance
        .decisions
        .iter()
        .map(|decision| decision.component_id.as_str())
        .collect();
    for diagnostic in &mut artifact.diagnostics.components {
        if accepted.contains(diagnostic.component_id.as_str()) {
            diagnostic.state = SolveReconciliationState::PromotableNew;
            diagnostic.reason = format!("auto_accept:{}", acceptance.policy.policy_id);
        }
    }
    artifact
        .review_groups
        .retain(|group| !accepted.contains(group.component_id.as_str()));
    artifact
        .diagnostics
        .review_group_seeds
        .retain(|group| !accepted.contains(group.component_id.as_str()));
    let carried = [SUMMARY_SPLIT_DIRECT_CUT_EDGES, SUMMARY_STANDALONE_SURFACES]
        .into_iter()
        .filter_map(|key| {
            artifact
                .diagnostics
                .summary
                .get(key)
                .map(|value| (key.to_string(), *value))
        })
        .collect::<Vec<_>>();
    artifact.diagnostics.summary = solve_diagnostics_summary(
        &artifact.diagnostics.components,
        &artifact.diagnostics.review_group_seeds,
    );
    artifact.diagnostics.summary.extend(carried);
    artifact.promotable_aliases = solve_alias_proposals(
        &artifact.entities,
        surfaces,
        &artifact.metadata.profile.canonical_type,
    )?;
    artifact.summary = solve_artifact_summary(
        &artifact.entities,
        &artifact.diagnostics,
        &artifact.promotable_aliases,
    );
    artifact.policy_acceptance = Some(acceptance);
    artifact.artifact_content_hash = hash_solve_artifact_without_self(artifact)?;
    artifact.metadata.artifact_content_hash = artifact.artifact_content_hash.clone();
    Ok(())
}

pub fn evaluate_solve_budget(
    components: &[SolveComponentBudgetInput],
    config: SolveBudgetConfig,
) -> Result<SolveBudgetReport, Refusal> {
    let policy = find_budget_policy(BudgetStage::Solve, BudgetLimit::MaxComponentSize)
        .ok_or_else(missing_solve_budget_policy_refusal)?;
    let mut ordered_components = components.to_vec();
    ordered_components.sort_by(|left, right| left.component_id.cmp(&right.component_id));

    let mut decisions = Vec::with_capacity(ordered_components.len());
    for component in &ordered_components {
        let observed = component.observed_size();
        let mut surface_ids = component.surface_ids.clone();
        surface_ids.sort();

        if observed <= config.max_component_size {
            decisions.push(SolveBudgetComponentDecision {
                component_id: component.component_id.clone(),
                action: SolveBudgetAction::Solve,
                policy_id: policy.id.to_string(),
                enforcement: policy.enforcement,
                observed,
                configured: config.max_component_size,
                surface_ids,
                reason: "within_component_budget".to_string(),
            });
            continue;
        }

        match config.oversized_component_policy {
            SolveOversizedComponentPolicy::BoundedAbstention => {
                decisions.push(SolveBudgetComponentDecision {
                    component_id: component.component_id.clone(),
                    action: SolveBudgetAction::Abstain,
                    policy_id: policy.id.to_string(),
                    enforcement: BudgetEnforcement::BoundedAbstention,
                    observed,
                    configured: config.max_component_size,
                    surface_ids,
                    reason: "component_size_exceeds_budget".to_string(),
                });
            }
            SolveOversizedComponentPolicy::Refuse => {
                return Err(solve_component_budget_refusal(
                    &component.component_id,
                    &surface_ids,
                    observed,
                    config.max_component_size,
                    policy.id,
                    policy.next_command,
                ));
            }
        }
    }

    Ok(SolveBudgetReport {
        policy_id: policy.id.to_string(),
        enforcement: policy.enforcement,
        configured: config.max_component_size,
        summary: solve_budget_summary(&decisions),
        components: decisions,
    })
}

pub fn evaluate_solve_component_budget(
    component: SolveComponentBudgetInput,
    config: SolveBudgetConfig,
) -> Result<SolveBudgetComponentDecision, Refusal> {
    let report = evaluate_solve_budget(&[component], config)?;
    Ok(report
        .components
        .into_iter()
        .next()
        .expect("single component report has one decision"))
}

const STANDALONE_SURFACE_CONSTRAINT_REASON: &str = "standalone_surface_no_support";

/// Strategy `solve:` section. Both settings default to the historical
/// behavior; nothing changes unless a strategy declares them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SolveGraphOptions {
    /// `hard_cannot_link: split_direct` (default `contradiction`).
    pub split_direct_hard_cannot_links: bool,
    /// `standalone_surfaces: include` (default `omit`).
    pub include_standalone_surfaces: bool,
}

impl SolveGraphOptions {
    pub fn from_strategy_document(document: &str) -> Result<Self, Refusal> {
        let value: serde_yaml::Value = serde_yaml::from_str(document)
            .map_err(|_| solve_options_refusal("invalid_strategy_document", None))?;
        let Some(section) = value.get("solve") else {
            return Ok(Self::default());
        };
        let Some(map) = section.as_mapping() else {
            return Err(solve_options_refusal(
                "solve_section_must_be_a_mapping",
                None,
            ));
        };
        let mut options = Self::default();
        for (key, setting) in map {
            let key = key.as_str().unwrap_or_default();
            let setting = setting.as_str().unwrap_or_default();
            match (key, setting) {
                ("hard_cannot_link", "contradiction") => {}
                ("hard_cannot_link", "split_direct") => {
                    options.split_direct_hard_cannot_links = true
                }
                ("standalone_surfaces", "omit") => {}
                ("standalone_surfaces", "include") => options.include_standalone_surfaces = true,
                _ => {
                    return Err(solve_options_refusal(
                        "unsupported_solve_setting",
                        Some((key, setting)),
                    ));
                }
            }
        }
        Ok(options)
    }

    /// Apply the declared options to the evidence graph before solving.
    pub fn apply(self, mut graph: EntityEvidenceGraph) -> EntityEvidenceGraph {
        if self.split_direct_hard_cannot_links {
            graph = graph.split_direct_hard_cannot_links();
        }
        if self.include_standalone_surfaces {
            graph = graph.include_standalone_surfaces();
        }
        graph
    }
}

fn solve_options_refusal(code: &str, setting: Option<(&str, &str)>) -> Refusal {
    solve_artifact_refusal(
        "Strategy `solve:` section is invalid",
        json!({
            "stage": "solve",
            "field": "solve",
            "code": code,
            "setting": setting.map(|(key, value)| json!({ "key": key, "value": value })),
            "supported": {
                "hard_cannot_link": ["contradiction", "split_direct"],
                "standalone_surfaces": ["omit", "include"]
            },
            "writes_performed": false
        }),
    )
}

pub fn evaluate_signed_graph_components(
    graph: &EntityEvidenceGraph,
) -> SolveComponentConstraintReport {
    let components = positive_components(graph);
    let mut support_by_component = vec![Vec::new(); components.len()];
    let mut cannot_link_by_component = vec![Vec::new(); components.len()];
    {
        let ownership = components
            .iter()
            .enumerate()
            .flat_map(|(index, component)| {
                component
                    .surface_ids
                    .iter()
                    .map(move |id| (id.as_str(), index))
            })
            .collect::<BTreeMap<_, _>>();
        let owner_of_pair = |left: &str, right: &str| {
            let left = ownership.get(left)?;
            let right = ownership.get(right)?;
            (left == right).then_some(*left)
        };
        // Preserve graph order within each component, including tie order.
        // Cross-component negatives do not contradict either component.
        for edge in &graph.support_edges {
            if let Some(owner) = owner_of_pair(&edge.left_surface_id, &edge.right_surface_id) {
                support_by_component[owner].push(edge);
            }
        }
        for edge in &graph.cannot_link_edges {
            if let Some(owner) = owner_of_pair(&edge.left_surface_id, &edge.right_surface_id) {
                cannot_link_by_component[owner].push(edge);
            }
        }
    }
    let mut decisions = components
        .into_iter()
        .zip(support_by_component)
        .zip(cannot_link_by_component)
        .map(|((component, support), cannot_link)| {
            evaluate_component_constraints(component, &support, &cannot_link)
        })
        .collect::<Vec<_>>();
    // Opt-in standalone surfaces (`graph.retained_surface_ids`): tag lone
    // surfaces with no support edge so reconciliation can report them as such.
    for decision in &mut decisions {
        if decision.surface_ids.len() == 1
            && decision.support_edge_count == 0
            && decision.action == SolveComponentAction::AutoMergeCandidate
            && graph
                .retained_surface_ids
                .contains(&decision.surface_ids[0])
        {
            decision.reason = STANDALONE_SURFACE_CONSTRAINT_REASON.to_string();
        }
    }
    decisions.sort_by(component_constraint_decision_cmp);

    SolveComponentConstraintReport {
        summary: component_constraint_summary(&decisions),
        components: decisions,
    }
}

pub fn reconcile_signed_graph_components(
    graph: &EntityEvidenceGraph,
    config: SolveReconciliationConfig,
) -> SolveReconciliationReport {
    let constraint_report = evaluate_signed_graph_components(graph);
    let incumbent_ids = graph
        .surface_nodes
        .iter()
        .filter_map(|node| {
            node.incumbent_canonical_id
                .as_ref()
                .map(|canonical_id| (node.surface_id.clone(), canonical_id.clone()))
        })
        .collect::<BTreeMap<_, _>>();

    let mut decisions = constraint_report
        .components
        .into_iter()
        .map(|component| reconcile_component(component, &incumbent_ids, config))
        .collect::<Vec<_>>();
    decisions.sort_by(reconciliation_decision_cmp);

    SolveReconciliationReport {
        summary: reconciliation_summary(&decisions),
        decisions,
    }
}

pub fn build_solve_diagnostics(
    graph: &EntityEvidenceGraph,
    config: SolveReconciliationConfig,
    provenance: &[SolveSurfaceProvenance],
) -> SolveDiagnosticsReport {
    let constraint_report = evaluate_signed_graph_components(graph);
    let reconciliation_report = reconcile_signed_graph_components(graph, config);
    let constraints_by_component = constraint_report
        .components
        .into_iter()
        .map(|component| (component.component_id.clone(), component))
        .collect::<BTreeMap<_, _>>();
    let provenance_by_surface = provenance_by_surface_id(provenance);

    let mut components = reconciliation_report
        .decisions
        .into_iter()
        .map(|decision| {
            let constraint = constraints_by_component
                .get(&decision.component_id)
                .expect("reconciliation decision has a matching constraint decision");
            solve_component_diagnostics(decision, constraint, &provenance_by_surface)
        })
        .collect::<Vec<_>>();
    components.sort_by(solve_component_diagnostics_cmp);

    let mut review_group_seeds = components
        .iter()
        .filter(|component| emits_review_group_seed(component.state))
        .map(review_group_seed)
        .collect::<Vec<_>>();
    review_group_seeds.sort_by(review_group_seed_cmp);

    let mut summary = solve_diagnostics_summary(&components, &review_group_seeds);
    // Opt-in modes only; absent keys keep default-mode artifacts byte-identical.
    if graph.split_direct_cut_edge_count > 0 {
        summary.insert(
            SUMMARY_SPLIT_DIRECT_CUT_EDGES.to_string(),
            graph.split_direct_cut_edge_count,
        );
    }
    let standalone = components
        .iter()
        .filter(|component| component.reason == STANDALONE_SURFACE_CONSTRAINT_REASON)
        .count() as u64;
    if standalone > 0 {
        summary.insert(SUMMARY_STANDALONE_SURFACES.to_string(), standalone);
    }

    SolveDiagnosticsReport {
        summary,
        components,
        review_group_seeds,
    }
}

const SUMMARY_SPLIT_DIRECT_CUT_EDGES: &str = "split_direct_cut_edges";
const SUMMARY_STANDALONE_SURFACES: &str = "standalone_surfaces";

fn validate_solve_metadata(metadata: &EntityArtifactMetadata) -> Result<(), Refusal> {
    if !metadata.profile.is_complete() {
        return Err(solve_artifact_refusal(
            "Solve artifact profile metadata is incomplete",
            json!({
                "stage": "solve",
                "field": "metadata.profile"
            }),
        ));
    }
    if metadata.strategy.id.trim().is_empty()
        || metadata.strategy.version.trim().is_empty()
        || metadata.strategy.content_hash.trim().is_empty()
    {
        return Err(solve_artifact_refusal(
            "Solve artifact strategy metadata is incomplete",
            json!({
                "stage": "solve",
                "field": "metadata.strategy"
            }),
        ));
    }
    if metadata.registry_snapshot.id.trim().is_empty()
        || metadata.registry_snapshot.version.trim().is_empty()
        || metadata
            .registry_snapshot
            .lookup_snapshot_hash
            .trim()
            .is_empty()
    {
        return Err(solve_artifact_refusal(
            "Solve artifact registry snapshot metadata is incomplete",
            json!({
                "stage": "solve",
                "field": "metadata.registry_snapshot"
            }),
        ));
    }
    Ok(())
}

fn required_solve_upstream_artifacts(
    metadata: &EntityArtifactMetadata,
) -> Result<Vec<EntityArtifactReference>, Refusal> {
    require_upstream_artifact(metadata, CANON_ENTITY_BLOCK_VERSION_V1)?;
    require_upstream_artifact(metadata, CANON_ENTITY_EVIDENCE_VERSION_V1)?;
    let mut upstream_artifacts = metadata.upstream_artifacts.clone();
    upstream_artifacts.sort_by(upstream_artifact_cmp);
    Ok(upstream_artifacts)
}

fn require_upstream_artifact(
    metadata: &EntityArtifactMetadata,
    version: &str,
) -> Result<(), Refusal> {
    let Some(reference) = metadata
        .upstream_artifacts
        .iter()
        .find(|reference| reference.version == version)
    else {
        return Err(solve_artifact_refusal(
            "Solve artifact requires upstream block and evidence artifact hashes",
            json!({
                "stage": "solve",
                "field": "metadata.upstream_artifacts",
                "missing_version": version
            }),
        ));
    };
    if reference.content_hash.trim().is_empty() {
        return Err(solve_artifact_refusal(
            "Solve artifact upstream artifact hash is required",
            json!({
                "stage": "solve",
                "field": "metadata.upstream_artifacts.content_hash",
                "version": version
            }),
        ));
    }
    Ok(())
}

fn solve_entity_records(decisions: Vec<SolveReconciliationDecision>) -> Vec<SolveEntityRecord> {
    let mut entities = decisions
        .into_iter()
        .map(|decision| SolveEntityRecord {
            component_id: decision.component_id,
            state: decision.state,
            reason: decision.reason,
            surface_ids: decision.surface_ids,
            incumbent_canonical_ids: decision.incumbent_canonical_ids,
            canonical_id: decision.canonical_id,
            candidate_id: decision.candidate_id,
            support_score_units: decision.support_score_units,
            adjusted_support_score_units: decision.adjusted_support_score_units,
            hard_cannot_link_count: decision.hard_cannot_link_count,
            soft_anti_merge_warning_count: decision.soft_anti_merge_warning_count,
            review_priority_reasons: decision.review_priority_reasons,
        })
        .collect::<Vec<_>>();
    entities.sort_by(solve_entity_record_cmp);
    entities
}

fn solve_artifact_summary(
    entities: &[SolveEntityRecord],
    diagnostics: &SolveDiagnosticsReport,
    promotable_aliases: &[SolveAliasProposal],
) -> EntityDeterministicSummary {
    let mut counts = BTreeMap::from([
        ("entity_count".to_string(), entities.len() as u64),
        (
            "promotable_alias_count".to_string(),
            promotable_aliases.len() as u64,
        ),
        (
            "resolved_existing".to_string(),
            entity_state_count(entities, SolveReconciliationState::ResolvedExisting),
        ),
        (
            "promotable_new".to_string(),
            entity_state_count(entities, SolveReconciliationState::PromotableNew),
        ),
        (
            "escrow".to_string(),
            entity_state_count(entities, SolveReconciliationState::Escrow),
        ),
        (
            "contradictions".to_string(),
            entity_state_count(entities, SolveReconciliationState::Contradiction),
        ),
        (
            "conflicts".to_string(),
            entity_state_count(entities, SolveReconciliationState::Conflict),
        ),
        (
            "review_group_count".to_string(),
            diagnostics.review_group_seeds.len() as u64,
        ),
    ]);
    for (key, value) in &diagnostics.summary {
        counts.insert(format!("diagnostics_{key}"), *value);
    }

    EntityDeterministicSummary {
        counts,
        labels: BTreeMap::from([(
            "decision_ledger".to_string(),
            "required_before_review_import_or_promotion".to_string(),
        )]),
    }
}

fn entity_state_count(entities: &[SolveEntityRecord], state: SolveReconciliationState) -> u64 {
    entities
        .iter()
        .filter(|entity| entity.state == state)
        .count() as u64
}

fn validate_review_groups_reference_entities(artifact: &SolveArtifact) -> Result<(), Refusal> {
    let component_ids = artifact
        .entities
        .iter()
        .map(|entity| entity.component_id.as_str())
        .collect::<BTreeSet<_>>();
    for seed in &artifact.review_groups {
        if !component_ids.contains(seed.component_id.as_str()) {
            return Err(solve_artifact_refusal(
                "Solve artifact review group references an unknown component",
                json!({
                    "stage": "solve",
                    "field": "review_groups.component_id",
                    "component_id": seed.component_id
                }),
            ));
        }
    }
    Ok(())
}

fn solve_alias_proposals(
    entities: &[SolveEntityRecord],
    surfaces: &[SolveAliasProposalSurface],
    canonical_type: &str,
) -> Result<Vec<SolveAliasProposal>, Refusal> {
    if canonical_type.trim().is_empty() {
        return Err(solve_artifact_refusal(
            "Solve alias proposals require profile canonical_type",
            json!({
                "stage": "solve",
                "field": "metadata.profile.canonical_type",
                "writes_performed": false
            }),
        ));
    }

    let mut surfaces_by_id = BTreeMap::new();
    for surface in surfaces {
        if surfaces_by_id
            .insert(surface.surface_id.as_str(), surface)
            .is_some()
        {
            return Err(solve_artifact_refusal(
                "Solve alias proposal inputs contain duplicate surface IDs",
                json!({
                    "stage": "solve",
                    "field": "alias_proposal_surfaces.surface_id",
                    "surface_id": surface.surface_id,
                    "writes_performed": false
                }),
            ));
        }
    }

    let mut aliases = BTreeMap::<(String, String, String), BTreeSet<String>>::new();
    for entity in entities.iter().filter(|entity| {
        entity.state == SolveReconciliationState::ResolvedExisting
            || (entity.state == SolveReconciliationState::PromotableNew
                && entity.reason.starts_with("auto_accept:"))
    }) {
        let Some(canonical_id) = entity.canonical_id.as_deref() else {
            return Err(invalid_resolved_existing_alias_entity(
                entity,
                "canonical_id",
            ));
        };
        if entity.state == SolveReconciliationState::ResolvedExisting
            && (entity.incumbent_canonical_ids.len() != 1
                || entity.incumbent_canonical_ids.first().map(String::as_str) != Some(canonical_id))
        {
            return Err(invalid_resolved_existing_alias_entity(
                entity,
                "incumbent_canonical_ids",
            ));
        }

        for surface_id in &entity.surface_ids {
            let Some(surface) = surfaces_by_id.get(surface_id.as_str()) else {
                continue;
            };
            if surface.exact_lookup_status != SolveAliasProposalSurfaceStatus::Unresolved {
                continue;
            }
            for raw_variant in &surface.raw_variants {
                let input = ascii_trim(raw_variant);
                if input.is_empty() {
                    continue;
                }
                aliases
                    .entry((
                        input.to_string(),
                        canonical_id.to_string(),
                        entity.component_id.clone(),
                    ))
                    .or_default()
                    .insert(surface.surface_id.clone());
            }
        }
    }

    aliases
        .into_iter()
        .map(
            |((input, canonical_id, component_id), source_surface_ids)| {
                solve_alias_proposal(
                    input,
                    canonical_id,
                    component_id,
                    canonical_type,
                    source_surface_ids.into_iter().collect(),
                )
            },
        )
        .collect()
}

fn solve_alias_proposal(
    input: String,
    canonical_id: String,
    component_id: String,
    canonical_type: &str,
    source_surface_ids: Vec<String>,
) -> Result<SolveAliasProposal, Refusal> {
    let allowed_actions = solve_alias_proposal_allowed_actions();
    let mut proposal = SolveAliasProposal {
        version: CANON_ENTITY_ALIAS_PROPOSAL_VERSION.to_string(),
        proposal_id: String::new(),
        content_hash: String::new(),
        input,
        canonical_id,
        canonical_type: canonical_type.to_string(),
        rule_id: "entity_solve_alias_proposal".to_string(),
        component_id,
        source_surface_ids,
        allowed_actions,
    };
    proposal.content_hash = solve_alias_proposal_content_hash(&proposal)?;
    proposal.proposal_id = format!("alias_proposal:{}", proposal.content_hash);
    Ok(proposal)
}

fn solve_alias_proposal_allowed_actions() -> Vec<String> {
    ["accept_alias", "reject_alias"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn solve_alias_proposal_content_hash(proposal: &SolveAliasProposal) -> Result<String, Refusal> {
    let material = json!({
        "version": proposal.version,
        "input": proposal.input,
        "canonical_id": proposal.canonical_id,
        "canonical_type": proposal.canonical_type,
        "rule_id": proposal.rule_id,
        "component_id": proposal.component_id,
        "source_surface_ids": proposal.source_surface_ids,
        "allowed_actions": proposal.allowed_actions
    });
    let bytes = serde_json::to_vec(&material).map_err(|error| {
        solve_artifact_refusal(
            "Failed to hash solve alias proposal",
            json!({
                "stage": "solve",
                "field": "promotable_aliases.content_hash",
                "error": error.to_string(),
                "writes_performed": false
            }),
        )
    })?;
    Ok(witness::hash_bytes(&bytes))
}

fn ascii_trim(value: &str) -> &str {
    value.trim_matches(|character: char| character.is_ascii_whitespace())
}

fn invalid_resolved_existing_alias_entity(
    entity: &SolveEntityRecord,
    field: &'static str,
) -> Refusal {
    solve_artifact_refusal(
        "ResolvedExisting alias proposals require exactly one incumbent canonical ID",
        json!({
            "stage": "solve",
            "field": field,
            "component_id": entity.component_id,
            "writes_performed": false
        }),
    )
}

fn validate_solve_alias_proposals(artifact: &SolveArtifact) -> Result<(), Refusal> {
    let entities_by_component = artifact
        .entities
        .iter()
        .map(|entity| (entity.component_id.as_str(), entity))
        .collect::<BTreeMap<_, _>>();
    let mut expected_order = artifact.promotable_aliases.clone();
    expected_order.sort_by(solve_alias_proposal_cmp);
    if expected_order != artifact.promotable_aliases {
        return Err(solve_artifact_refusal(
            "Solve alias proposals must be sorted deterministically",
            json!({
                "stage": "solve",
                "field": "promotable_aliases",
                "writes_performed": false
            }),
        ));
    }

    let mut seen_inputs = BTreeSet::new();
    let mut seen_proposal_ids = BTreeSet::new();
    for proposal in &artifact.promotable_aliases {
        if proposal.version != CANON_ENTITY_ALIAS_PROPOSAL_VERSION {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal has the wrong contract version",
                proposal,
                "version",
            ));
        }
        if ascii_trim(&proposal.input).is_empty() || proposal.input != ascii_trim(&proposal.input) {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal input must be non-empty and trimmed",
                proposal,
                "input",
            ));
        }
        if !seen_inputs.insert(proposal.input.as_str()) {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposals contain duplicate inputs",
                proposal,
                "input",
            ));
        }
        if !seen_proposal_ids.insert(proposal.proposal_id.as_str()) {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposals contain duplicate proposal IDs",
                proposal,
                "proposal_id",
            ));
        }
        if proposal.canonical_id.trim().is_empty()
            || proposal.canonical_type.trim().is_empty()
            || proposal.rule_id.trim().is_empty()
            || proposal.component_id.trim().is_empty()
            || proposal.proposal_id.trim().is_empty()
            || proposal.content_hash.trim().is_empty()
            || proposal.source_surface_ids.is_empty()
        {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal is missing required binding fields",
                proposal,
                "promotable_aliases",
            ));
        }
        if proposal.rule_id != "entity_solve_alias_proposal" {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal rule ID is not canonical",
                proposal,
                "rule_id",
            ));
        }
        let mut expected_surfaces = proposal.source_surface_ids.clone();
        expected_surfaces.sort();
        expected_surfaces.dedup();
        if expected_surfaces != proposal.source_surface_ids {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal source surfaces must be sorted and deduplicated",
                proposal,
                "source_surface_ids",
            ));
        }
        let expected_hash = solve_alias_proposal_content_hash(proposal)?;
        let expected_id = format!("alias_proposal:{expected_hash}");
        if proposal.content_hash != expected_hash {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal content hash does not match canonical bytes",
                proposal,
                "content_hash",
            ));
        }
        if proposal.proposal_id != expected_id {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal ID does not match canonical content hash",
                proposal,
                "proposal_id",
            ));
        }
        if proposal.allowed_actions != solve_alias_proposal_allowed_actions() {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal allowed actions are not canonical",
                proposal,
                "allowed_actions",
            ));
        }
        if proposal.canonical_type != artifact.metadata.profile.canonical_type {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal canonical_type must match the profile",
                proposal,
                "canonical_type",
            ));
        }
        let Some(entity) = entities_by_component.get(proposal.component_id.as_str()) else {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal references an unknown component",
                proposal,
                "component_id",
            ));
        };
        if !matches!(
            entity.state,
            SolveReconciliationState::ResolvedExisting | SolveReconciliationState::PromotableNew
        ) || entity.canonical_id.as_deref() != Some(proposal.canonical_id.as_str())
        {
            return Err(invalid_solve_alias_proposal(
                "Solve alias proposal must reference a ResolvedExisting entity",
                proposal,
                "component_id",
            ));
        }
        for surface_id in &proposal.source_surface_ids {
            if !entity.surface_ids.contains(surface_id) {
                return Err(invalid_solve_alias_proposal(
                    "Solve alias proposal source surface is outside the resolved component",
                    proposal,
                    "source_surface_ids",
                ));
            }
        }
    }
    Ok(())
}

fn invalid_solve_alias_proposal(
    message: &'static str,
    proposal: &SolveAliasProposal,
    field: &'static str,
) -> Refusal {
    solve_artifact_refusal(
        message,
        json!({
            "stage": "solve",
            "field": field,
            "component_id": proposal.component_id,
            "input": proposal.input,
            "writes_performed": false
        }),
    )
}

fn solve_alias_proposal_cmp(
    left: &SolveAliasProposal,
    right: &SolveAliasProposal,
) -> std::cmp::Ordering {
    left.input
        .cmp(&right.input)
        .then_with(|| left.canonical_id.cmp(&right.canonical_id))
        .then_with(|| left.component_id.cmp(&right.component_id))
        .then_with(|| left.source_surface_ids.cmp(&right.source_surface_ids))
}

fn hash_solve_artifact_without_self(artifact: &SolveArtifact) -> Result<String, Refusal> {
    let mut hashable = artifact.clone();
    hashable.artifact_content_hash.clear();
    hashable.metadata.artifact_content_hash.clear();
    let bytes = serde_json::to_vec(&hashable).map_err(|error| {
        solve_artifact_refusal(
            "Failed to hash solve artifact",
            json!({
                "stage": "solve",
                "error": error.to_string(),
                "writes_performed": false
            }),
        )
    })?;
    Ok(witness::hash_bytes(&bytes))
}

fn upstream_artifact_cmp(
    left: &EntityArtifactReference,
    right: &EntityArtifactReference,
) -> std::cmp::Ordering {
    left.version
        .cmp(&right.version)
        .then_with(|| left.content_hash.cmp(&right.content_hash))
}

fn solve_entity_record_cmp(
    left: &SolveEntityRecord,
    right: &SolveEntityRecord,
) -> std::cmp::Ordering {
    left.component_id
        .cmp(&right.component_id)
        .then_with(|| left.surface_ids.cmp(&right.surface_ids))
        .then_with(|| {
            left.incumbent_canonical_ids
                .cmp(&right.incumbent_canonical_ids)
        })
}

fn solve_artifact_refusal(message: &'static str, detail: serde_json::Value) -> Refusal {
    EntityRefusalKind::ArtifactContract.to_refusal(
        message,
        detail,
        Some(
            "canon entity solve <ROWS> --evidence <EVIDENCE_ARTIFACT.json> --registry <REGISTRY_DIR>"
                .to_string(),
        ),
    )
}

fn solve_component_diagnostics(
    decision: SolveReconciliationDecision,
    constraint: &SolveComponentConstraintDecision,
    provenance_by_surface: &BTreeMap<String, (u64, u64)>,
) -> SolveComponentDiagnostics {
    let negative_score_units = constraint
        .strongest_negative_cut
        .as_ref()
        .map(|cut| cut.score_units)
        .unwrap_or(ScoreUnits::ZERO);
    let score_margin_units =
        subtract_score_units(decision.adjusted_support_score_units, negative_score_units);
    let (affected_rows, affected_deals) =
        affected_counts(&decision.surface_ids, provenance_by_surface);
    let review_priority_reasons = review_priority_reasons_for_diagnostics(&decision);

    SolveComponentDiagnostics {
        component_id: decision.component_id,
        state: decision.state,
        reason: decision.reason,
        surface_ids: decision.surface_ids,
        support_score_units: decision.support_score_units,
        adjusted_support_score_units: decision.adjusted_support_score_units,
        negative_score_units,
        score_margin_units,
        strongest_positive_cut: constraint.strongest_positive_cut.clone(),
        strongest_negative_cut: constraint.strongest_negative_cut.clone(),
        affected_rows,
        affected_deals,
        review_priority_reasons,
    }
}

fn review_group_seed(component: &SolveComponentDiagnostics) -> SolveReviewGroupSeed {
    SolveReviewGroupSeed {
        review_group_id: format!(
            "review:{}",
            stable_component_suffix(&component.component_id)
        ),
        ambiguity_key: format!("{:?}:{}", component.state, component.reason).to_ascii_lowercase(),
        component_id: component.component_id.clone(),
        state: component.state,
        priority_reasons: component.review_priority_reasons.clone(),
        affected_rows: component.affected_rows,
        affected_deals: component.affected_deals,
        surface_ids: component.surface_ids.clone(),
    }
}

fn emits_review_group_seed(state: SolveReconciliationState) -> bool {
    matches!(
        state,
        SolveReconciliationState::Escrow
            | SolveReconciliationState::Conflict
            | SolveReconciliationState::Contradiction
    )
}

fn review_priority_reasons_for_diagnostics(decision: &SolveReconciliationDecision) -> Vec<String> {
    let mut reasons = decision.review_priority_reasons.clone();
    match decision.state {
        SolveReconciliationState::Conflict => reasons.push("incumbent_conflict".to_string()),
        SolveReconciliationState::Contradiction => reasons.push("hard_cannot_link".to_string()),
        SolveReconciliationState::Escrow => reasons.push(decision.reason.clone()),
        SolveReconciliationState::ResolvedExisting | SolveReconciliationState::PromotableNew => {}
    }
    reasons.sort();
    reasons.dedup();
    reasons
}

fn provenance_by_surface_id(provenance: &[SolveSurfaceProvenance]) -> BTreeMap<String, (u64, u64)> {
    let mut by_surface = BTreeMap::<String, (u64, u64)>::new();
    for record in provenance {
        let counts = by_surface.entry(record.surface_id.clone()).or_default();
        counts.0 = counts.0.saturating_add(record.row_count);
        counts.1 = counts.1.saturating_add(record.deal_count);
    }
    by_surface
}

fn affected_counts(
    surface_ids: &[String],
    provenance_by_surface: &BTreeMap<String, (u64, u64)>,
) -> (u64, u64) {
    surface_ids
        .iter()
        .filter_map(|surface_id| provenance_by_surface.get(surface_id))
        .fold((0u64, 0u64), |(rows, deals), (row_count, deal_count)| {
            (
                rows.saturating_add(*row_count),
                deals.saturating_add(*deal_count),
            )
        })
}

fn solve_diagnostics_summary(
    components: &[SolveComponentDiagnostics],
    review_group_seeds: &[SolveReviewGroupSeed],
) -> BTreeMap<String, u64> {
    BTreeMap::from([
        ("component_count".to_string(), components.len() as u64),
        (
            "review_group_count".to_string(),
            review_group_seeds.len() as u64,
        ),
        (
            "affected_rows".to_string(),
            components
                .iter()
                .map(|component| component.affected_rows)
                .sum(),
        ),
        (
            "affected_deals".to_string(),
            components
                .iter()
                .map(|component| component.affected_deals)
                .sum(),
        ),
        (
            "contradiction_count".to_string(),
            components
                .iter()
                .filter(|component| component.state == SolveReconciliationState::Contradiction)
                .count() as u64,
        ),
        (
            "escrow_count".to_string(),
            components
                .iter()
                .filter(|component| component.state == SolveReconciliationState::Escrow)
                .count() as u64,
        ),
        (
            "conflict_count".to_string(),
            components
                .iter()
                .filter(|component| component.state == SolveReconciliationState::Conflict)
                .count() as u64,
        ),
    ])
}

fn solve_component_diagnostics_cmp(
    left: &SolveComponentDiagnostics,
    right: &SolveComponentDiagnostics,
) -> std::cmp::Ordering {
    left.component_id
        .cmp(&right.component_id)
        .then_with(|| left.surface_ids.cmp(&right.surface_ids))
}

fn review_group_seed_cmp(
    left: &SolveReviewGroupSeed,
    right: &SolveReviewGroupSeed,
) -> std::cmp::Ordering {
    left.ambiguity_key
        .cmp(&right.ambiguity_key)
        .then_with(|| right.affected_rows.cmp(&left.affected_rows))
        .then_with(|| right.affected_deals.cmp(&left.affected_deals))
        .then_with(|| left.component_id.cmp(&right.component_id))
}

fn stable_component_suffix(component_id: &str) -> String {
    component_id
        .strip_prefix("component:")
        .unwrap_or(component_id)
        .replace(':', "_")
}

fn reconcile_component(
    component: SolveComponentConstraintDecision,
    incumbent_ids: &BTreeMap<String, String>,
    config: SolveReconciliationConfig,
) -> SolveReconciliationDecision {
    let component_incumbent_ids = component_incumbent_ids(&component.surface_ids, incumbent_ids);
    let hard_cannot_link_count = component.hard_cannot_link_violations.len() as u64;
    let soft_anti_merge_warning_count = component.soft_anti_merge_warnings.len() as u64;

    let (state, reason, canonical_id, candidate_id) =
        if component.action == SolveComponentAction::Contradiction {
            (
                SolveReconciliationState::Contradiction,
                "hard_cannot_link_constraint",
                None,
                None,
            )
        } else if component_incumbent_ids.len() > 1 {
            (
                SolveReconciliationState::Conflict,
                "multiple_incumbent_canonical_ids",
                None,
                None,
            )
        } else if let Some(canonical_id) = component_incumbent_ids.first() {
            if component.action == SolveComponentAction::Review {
                (
                    SolveReconciliationState::Escrow,
                    "incumbent_component_requires_review",
                    None,
                    None,
                )
            } else {
                (
                    SolveReconciliationState::ResolvedExisting,
                    "single_incumbent_inherits_existing_id",
                    Some(canonical_id.clone()),
                    None,
                )
            }
        } else if component.reason == STANDALONE_SURFACE_CONSTRAINT_REASON {
            // Only reachable when the strategy retains standalone surfaces
            // (`solve:` section). A lone surface carries no merge claim and can
            // never be auto-promoted (the policy requires multi-surface
            // evidence), so it is surfaced for review and batch minting.
            (
                SolveReconciliationState::Escrow,
                "standalone_surface_no_support",
                None,
                None,
            )
        } else if component.adjusted_support_score_units < config.minimum_adjusted_support_units {
            (
                SolveReconciliationState::Escrow,
                "below_support_threshold",
                None,
                None,
            )
        } else if component.action == SolveComponentAction::Review {
            (
                SolveReconciliationState::Escrow,
                "soft_anti_merge_requires_review",
                None,
                None,
            )
        } else {
            match config.new_id_policy {
                SolveNewIdPolicy::DelegateToPromotion => (
                    SolveReconciliationState::PromotableNew,
                    "new_id_delegated_to_promotion_policy",
                    None,
                    Some(promotable_candidate_id(&component.component_id)),
                ),
                SolveNewIdPolicy::EscrowOnly => (
                    SolveReconciliationState::Escrow,
                    "new_id_promotion_deferred_by_policy",
                    None,
                    None,
                ),
            }
        };

    SolveReconciliationDecision {
        component_id: component.component_id,
        state,
        reason: reason.to_string(),
        surface_ids: component.surface_ids,
        incumbent_canonical_ids: component_incumbent_ids,
        canonical_id,
        candidate_id,
        constraint_action: component.action,
        support_score_units: component.raw_support_score_units,
        adjusted_support_score_units: component.adjusted_support_score_units,
        hard_cannot_link_count,
        soft_anti_merge_warning_count,
        review_priority_reasons: component.review_priority_reasons,
    }
}

fn component_incumbent_ids(
    surface_ids: &[String],
    incumbent_ids: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut ids = surface_ids
        .iter()
        .filter_map(|surface_id| incumbent_ids.get(surface_id).cloned())
        .collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    ids
}

fn promotable_candidate_id(component_id: &str) -> String {
    let suffix = component_id
        .strip_prefix("component:")
        .unwrap_or(component_id)
        .replace(':', "_");
    format!("candidate:{suffix}")
}

fn reconciliation_summary(decisions: &[SolveReconciliationDecision]) -> BTreeMap<String, u64> {
    let component_count = decisions.len() as u64;
    let resolved_existing_count =
        reconciliation_state_count(decisions, SolveReconciliationState::ResolvedExisting);
    let promotable_new_count =
        reconciliation_state_count(decisions, SolveReconciliationState::PromotableNew);
    let escrow_count = reconciliation_state_count(decisions, SolveReconciliationState::Escrow);
    let conflict_count = reconciliation_state_count(decisions, SolveReconciliationState::Conflict);
    let contradiction_count =
        reconciliation_state_count(decisions, SolveReconciliationState::Contradiction);

    BTreeMap::from([
        ("component_count".to_string(), component_count),
        (
            "resolved_existing_count".to_string(),
            resolved_existing_count,
        ),
        ("promotable_new_count".to_string(), promotable_new_count),
        ("escrow_count".to_string(), escrow_count),
        ("conflict_count".to_string(), conflict_count),
        ("contradiction_count".to_string(), contradiction_count),
    ])
}

fn reconciliation_state_count(
    decisions: &[SolveReconciliationDecision],
    state: SolveReconciliationState,
) -> u64 {
    decisions
        .iter()
        .filter(|decision| decision.state == state)
        .count() as u64
}

fn reconciliation_decision_cmp(
    left: &SolveReconciliationDecision,
    right: &SolveReconciliationDecision,
) -> std::cmp::Ordering {
    left.component_id
        .cmp(&right.component_id)
        .then_with(|| left.surface_ids.cmp(&right.surface_ids))
        .then_with(|| {
            left.incumbent_canonical_ids
                .cmp(&right.incumbent_canonical_ids)
        })
}

fn evaluate_component_constraints(
    component: PositiveSolveComponent,
    support_edges: &[&SignedEvidenceEdge],
    cannot_link_edges: &[&CannotLinkEvidenceEdge],
) -> SolveComponentConstraintDecision {
    let mut hard_cannot_link_violations = cannot_link_edges
        .iter()
        .copied()
        .filter(|edge| edge.hard_cannot_link)
        .map(cannot_link_violation)
        .collect::<Vec<_>>();
    hard_cannot_link_violations.sort_by(cannot_link_violation_cmp);

    let mut soft_anti_merge_warnings = cannot_link_edges
        .iter()
        .copied()
        .filter(|edge| !edge.hard_cannot_link)
        .map(cannot_link_violation)
        .collect::<Vec<_>>();
    soft_anti_merge_warnings.sort_by(cannot_link_violation_cmp);

    let strongest_positive_cut = support_edges
        .iter()
        .copied()
        .max_by(|left, right| signed_edge_strength_cmp(left, right))
        .map(signed_evidence_cut);
    let strongest_negative_cut = cannot_link_edges
        .iter()
        .copied()
        .max_by(|left, right| cannot_link_strength_cmp(left, right))
        .map(cannot_link_evidence_cut);
    let raw_support_score_units = strongest_positive_cut
        .as_ref()
        .map(|cut| cut.score_units)
        .unwrap_or(ScoreUnits::ZERO);
    let soft_penalty = ScoreUnits::saturating_from_units(
        soft_anti_merge_warnings
            .iter()
            .map(|warning| u64::from(warning.score_units.as_u32()))
            .sum(),
    );
    let adjusted_support_score_units = subtract_score_units(raw_support_score_units, soft_penalty);

    let mut review_priority_reasons = Vec::new();
    let (action, reason) = if !hard_cannot_link_violations.is_empty() {
        review_priority_reasons.push("hard_cannot_link".to_string());
        (
            SolveComponentAction::Contradiction,
            "hard_cannot_link_inside_positive_component",
        )
    } else if !soft_anti_merge_warnings.is_empty() {
        review_priority_reasons.push("soft_anti_merge".to_string());
        (
            SolveComponentAction::Review,
            "soft_anti_merge_inside_positive_component",
        )
    } else {
        (
            SolveComponentAction::AutoMergeCandidate,
            "positive_component_without_cannot_link",
        )
    };

    SolveComponentConstraintDecision {
        component_id: component.component_id,
        action,
        reason: reason.to_string(),
        surface_ids: component.surface_ids,
        support_edge_count: support_edges.len() as u64,
        hard_cannot_link_violations,
        soft_anti_merge_warnings,
        strongest_positive_cut,
        strongest_negative_cut,
        raw_support_score_units,
        adjusted_support_score_units,
        review_priority_reasons,
    }
}

fn positive_components(graph: &EntityEvidenceGraph) -> Vec<PositiveSolveComponent> {
    let mut union_find = SurfaceUnionFind::default();
    for node in &graph.surface_nodes {
        if node.incumbent_canonical_id.is_some() {
            union_find.insert(node.surface_id.clone());
        }
    }
    for surface_id in &graph.retained_surface_ids {
        union_find.insert(surface_id.clone());
    }
    for edge in &graph.support_edges {
        union_find.union(&edge.left_surface_id, &edge.right_surface_id);
    }
    for hyperedge in &graph.exact_bucket_hyperedges {
        let mut explicit_surface_ids = hyperedge
            .explicit_surface_ids
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        explicit_surface_ids.sort();
        union_all(&mut union_find, &explicit_surface_ids);

        for range in &hyperedge.surface_ranges {
            union_find.union(&range.start_surface_id, &range.end_surface_id);
        }
    }

    union_find.into_components()
}

fn union_all(union_find: &mut SurfaceUnionFind, surface_ids: &[String]) {
    if let Some(first) = surface_ids.first() {
        for surface_id in surface_ids.iter().skip(1) {
            union_find.union(first, surface_id);
        }
    }
}

fn signed_evidence_cut(edge: &SignedEvidenceEdge) -> SolveEvidenceCut {
    SolveEvidenceCut {
        left_surface_id: edge.left_surface_id.clone(),
        right_surface_id: edge.right_surface_id.clone(),
        score_units: edge.score_units,
        evidence_count: edge.evidence.len() as u64,
        evidence_reason_codes: evidence_reason_codes(
            edge.evidence.iter().map(|hit| hit.reason_code.as_str()),
        ),
        evidence_hits: solve_evidence_cut_hits(&edge.evidence),
    }
}

fn cannot_link_evidence_cut(edge: &CannotLinkEvidenceEdge) -> SolveEvidenceCut {
    SolveEvidenceCut {
        left_surface_id: edge.left_surface_id.clone(),
        right_surface_id: edge.right_surface_id.clone(),
        score_units: edge.score_units,
        evidence_count: edge.evidence.len() as u64,
        evidence_reason_codes: evidence_reason_codes(
            edge.evidence.iter().map(|hit| hit.reason_code.as_str()),
        ),
        evidence_hits: solve_evidence_cut_hits(&edge.evidence),
    }
}

fn solve_evidence_cut_hits(hits: &[EdgeEvidenceHit]) -> Vec<SolveEvidenceCutHit> {
    hits.iter()
        .map(|hit| SolveEvidenceCutHit {
            lane: hit.lane,
            namespace: hit.namespace.clone(),
            operator_id: hit.operator_id.clone(),
            reason_code: hit.reason_code.clone(),
            score_units: hit.score_units,
            hard_cannot_link: hit.hard_cannot_link,
            explanation: hit.explanation.clone(),
        })
        .collect()
}

fn cannot_link_violation(edge: &CannotLinkEvidenceEdge) -> SolveCannotLinkViolation {
    SolveCannotLinkViolation {
        left_surface_id: edge.left_surface_id.clone(),
        right_surface_id: edge.right_surface_id.clone(),
        score_units: edge.score_units,
        hard_cannot_link: edge.hard_cannot_link,
        evidence_count: edge.evidence.len() as u64,
        evidence_reason_codes: evidence_reason_codes(
            edge.evidence.iter().map(|hit| hit.reason_code.as_str()),
        ),
        evidence_operator_ids: evidence_operator_ids(
            edge.evidence.iter().map(|hit| hit.operator_id.as_str()),
        ),
    }
}

fn evidence_reason_codes<'a>(codes: impl Iterator<Item = &'a str>) -> Vec<String> {
    dedup_sorted_strings(codes)
}

fn evidence_operator_ids<'a>(operator_ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    dedup_sorted_strings(operator_ids)
}

fn dedup_sorted_strings<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut values = values.map(str::to_string).collect::<Vec<_>>();
    values.sort();
    values.dedup();
    values
}

fn subtract_score_units(left: ScoreUnits, right: ScoreUnits) -> ScoreUnits {
    ScoreUnits::from_scaled(left.as_u32().saturating_sub(right.as_u32()))
        .expect("subtracting bounded score units remains inside score scale")
}

fn component_constraint_summary(
    decisions: &[SolveComponentConstraintDecision],
) -> BTreeMap<String, u64> {
    let component_count = decisions.len() as u64;
    let auto_merge_candidate_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveComponentAction::AutoMergeCandidate)
        .count() as u64;
    let review_component_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveComponentAction::Review)
        .count() as u64;
    let contradiction_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveComponentAction::Contradiction)
        .count() as u64;
    let hard_cannot_link_count = decisions
        .iter()
        .map(|decision| decision.hard_cannot_link_violations.len() as u64)
        .sum();
    let soft_anti_merge_warning_count = decisions
        .iter()
        .map(|decision| decision.soft_anti_merge_warnings.len() as u64)
        .sum();

    BTreeMap::from([
        ("component_count".to_string(), component_count),
        (
            "auto_merge_candidate_count".to_string(),
            auto_merge_candidate_count,
        ),
        ("review_component_count".to_string(), review_component_count),
        ("contradiction_count".to_string(), contradiction_count),
        ("hard_cannot_link_count".to_string(), hard_cannot_link_count),
        (
            "soft_anti_merge_warning_count".to_string(),
            soft_anti_merge_warning_count,
        ),
    ])
}

fn component_constraint_decision_cmp(
    left: &SolveComponentConstraintDecision,
    right: &SolveComponentConstraintDecision,
) -> std::cmp::Ordering {
    left.component_id
        .cmp(&right.component_id)
        .then_with(|| left.surface_ids.cmp(&right.surface_ids))
}

fn signed_edge_strength_cmp(
    left: &SignedEvidenceEdge,
    right: &SignedEvidenceEdge,
) -> std::cmp::Ordering {
    left.score_units
        .cmp(&right.score_units)
        .then_with(|| right.left_surface_id.cmp(&left.left_surface_id))
        .then_with(|| right.right_surface_id.cmp(&left.right_surface_id))
}

fn cannot_link_strength_cmp(
    left: &CannotLinkEvidenceEdge,
    right: &CannotLinkEvidenceEdge,
) -> std::cmp::Ordering {
    left.hard_cannot_link
        .cmp(&right.hard_cannot_link)
        .then_with(|| left.score_units.cmp(&right.score_units))
        .then_with(|| right.left_surface_id.cmp(&left.left_surface_id))
        .then_with(|| right.right_surface_id.cmp(&left.right_surface_id))
}

fn cannot_link_violation_cmp(
    left: &SolveCannotLinkViolation,
    right: &SolveCannotLinkViolation,
) -> std::cmp::Ordering {
    left.left_surface_id
        .cmp(&right.left_surface_id)
        .then_with(|| left.right_surface_id.cmp(&right.right_surface_id))
        .then_with(|| right.hard_cannot_link.cmp(&left.hard_cannot_link))
        .then_with(|| right.score_units.cmp(&left.score_units))
}

#[derive(Debug, Clone)]
struct PositiveSolveComponent {
    component_id: String,
    surface_ids: Vec<String>,
}

#[derive(Debug, Default)]
pub(crate) struct SurfaceUnionFind {
    parent: BTreeMap<String, String>,
}

impl SurfaceUnionFind {
    fn insert(&mut self, surface_id: String) {
        self.parent.entry(surface_id.clone()).or_insert(surface_id);
    }

    pub(crate) fn union(&mut self, left_surface_id: &str, right_surface_id: &str) {
        self.insert(left_surface_id.to_string());
        self.insert(right_surface_id.to_string());

        let left_root = self.find(left_surface_id);
        let right_root = self.find(right_surface_id);
        if left_root == right_root {
            return;
        }

        if left_root < right_root {
            self.parent.insert(right_root, left_root);
        } else {
            self.parent.insert(left_root, right_root);
        }
    }

    pub(crate) fn find(&mut self, surface_id: &str) -> String {
        let mut current = self
            .parent
            .get(surface_id)
            .cloned()
            .unwrap_or_else(|| surface_id.to_string());
        loop {
            let parent = self
                .parent
                .get(&current)
                .cloned()
                .unwrap_or_else(|| current.clone());
            if parent == current {
                break;
            }
            current = parent;
        }

        let root = current;
        let mut current = surface_id.to_string();
        while let Some(parent) = self.parent.get(&current).cloned() {
            if parent == root {
                break;
            }
            self.parent.insert(current.clone(), root.clone());
            current = parent;
        }
        root
    }

    fn into_components(mut self) -> Vec<PositiveSolveComponent> {
        let surface_ids = self.parent.keys().cloned().collect::<Vec<_>>();
        let mut by_root = BTreeMap::<String, Vec<String>>::new();
        for surface_id in surface_ids {
            let root = self.find(&surface_id);
            by_root.entry(root).or_default().push(surface_id);
        }

        by_root
            .into_iter()
            .map(|(root, mut surface_ids)| {
                surface_ids.sort();
                PositiveSolveComponent {
                    component_id: format!("component:{root}"),
                    surface_ids,
                }
            })
            .collect()
    }
}

fn solve_budget_summary(decisions: &[SolveBudgetComponentDecision]) -> BTreeMap<String, u64> {
    let component_count = u64::try_from(decisions.len()).expect("component count fits u64");
    let solved_component_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveBudgetAction::Solve)
        .count();
    let abstained_component_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveBudgetAction::Abstain)
        .count();
    let surface_count = decisions
        .iter()
        .map(|decision| decision.observed)
        .sum::<u64>();
    let abstained_surface_count = decisions
        .iter()
        .filter(|decision| decision.action == SolveBudgetAction::Abstain)
        .map(|decision| decision.observed)
        .sum::<u64>();
    let largest_component_size = decisions
        .iter()
        .map(|decision| decision.observed)
        .max()
        .unwrap_or_default();

    BTreeMap::from([
        ("component_count".to_string(), component_count),
        (
            "solved_component_count".to_string(),
            u64::try_from(solved_component_count).expect("solved component count fits u64"),
        ),
        (
            "abstained_component_count".to_string(),
            u64::try_from(abstained_component_count).expect("abstained component count fits u64"),
        ),
        ("surface_count".to_string(), surface_count),
        (
            "abstained_surface_count".to_string(),
            abstained_surface_count,
        ),
        ("largest_component_size".to_string(), largest_component_size),
    ])
}

fn solve_component_budget_refusal(
    component_id: &str,
    surface_ids: &[String],
    observed: u64,
    configured: u64,
    policy_id: &str,
    next_command: &str,
) -> Refusal {
    EntityRefusalKind::ArtifactContract.to_refusal(
        "Solve component budget exceeded before safe solving",
        json!({
            "stage": "solve",
            "policy_id": policy_id,
            "component_id": component_id,
            "observed": observed,
            "configured": configured,
            "surface_ids": surface_ids,
            "recovery": "Keep the oversized component in escrow or explicitly configure a larger solve component cap"
        }),
        Some(next_command.to_string()),
    )
}

fn missing_solve_budget_policy_refusal() -> Refusal {
    EntityRefusalKind::ArtifactContract.to_refusal(
        "Solve component budget policy is missing",
        json!({
            "stage": "solve",
            "policy_id": "solve.max_component_size",
            "recovery": "Restore the shared entity budget policy table before running solve"
        }),
        Some("canon entity solve <ROWS> --strategy <STRATEGY.yaml> --evidence <EVIDENCE_ARTIFACT.json> --registry <REGISTRY_DIR>".to_string()),
    )
}
