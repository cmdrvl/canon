//! Record the solver's decision inputs alongside each unresolved edge.
use super::{EdgeFacts, SessionRules};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) fn preview(
    session: &std::path::Path,
    solve: &super::SessionSolveArtifact,
    facts: &[serde_json::Value],
) -> Option<Vec<crate::entity::session_explain::SessionWhatIfChange>> {
    let snapshot =
        super::open_required_stream(session, super::SESSION_SOLVE_STREAM_ID, "solve").ok()?;
    if !super::retained_policy_matches(&snapshot, solve) || !solve.shared_names.is_empty() {
        return None;
    }
    let path = "solve/rules.yaml";
    let yaml = std::str::from_utf8(snapshot.read_logical_file(path)?).ok()?;
    let (rules, hash) = super::rules::parse_rules_text(std::path::Path::new(path), yaml).ok()?;
    let manifest = super::read_manifest(session).ok()?;
    let records = facts
        .iter()
        .map(|value| crate::session::preview_record(value, &manifest.evidence_vocabulary_hash))
        .collect::<Option<Vec<_>>>()?;
    let after = super::compute_solve(session, rules, hash, None, records)
        .ok()?
        .artifact;
    if after.inputs != solve.inputs {
        return None;
    }
    Some(crate::entity::session_explain::edge_changes(solve, &after))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRequirements {
    pub endpoints: [Vec<String>; 2],
    pub incumbents: [Option<String>; 2],
    pub support: Vec<Support>,
    pub eligible_types: Vec<String>,
    pub credited_types: Vec<String>,
    pub origin_components: BTreeSet<BTreeSet<String>>,
    pub alternatives: Vec<Alternative>,
    pub trade_name_only: bool,
    pub hard_stop: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Support {
    pub evidence_id: String,
    pub kind: String,
    pub eligible: bool,
    pub assertion_origins: BTreeSet<BTreeSet<String>>,
    pub endpoint_origins: BTreeSet<BTreeSet<String>>,
    pub applies_to_surface: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alternative {
    pub missing_required: Vec<String>,
    pub additional_types: usize,
    pub additional_origins: usize,
    pub possible: bool,
}

impl Alternative {
    fn satisfied(&self) -> bool {
        self.missing_required.is_empty()
            && self.additional_types == 0
            && self.additional_origins == 0
    }
}

impl EvidenceRequirements {
    pub(crate) fn for_candidate(rules: &SessionRules, endpoints: &[String; 2]) -> Self {
        let mut result = Self::for_edge(&EdgeFacts::default(), rules);
        result.endpoints = endpoints.clone().map(|id| vec![id]);
        result
    }

    pub(super) fn for_edge(facts: &EdgeFacts, rules: &SessionRules) -> Self {
        let eligible_types = rules.tier_b_types.clone();
        let credited_types = facts
            .evidence_types
            .iter()
            .filter(|kind| eligible_types.contains(kind))
            .cloned()
            .collect::<Vec<_>>();
        let trade_name_only = facts.trade_name
            && !facts.ordinary_name_equivalent
            && credited_types == ["name_equivalent"];
        let alternatives = rules
            .tier_b_alternatives
            .iter()
            .map(|rule| Alternative {
                missing_required: rule
                    .required_evidence_types
                    .iter()
                    .filter(|kind| !credited_types.contains(kind))
                    .cloned()
                    .collect(),
                additional_types: rule.min_evidence_types.saturating_sub(credited_types.len()),
                additional_origins: rule
                    .min_independent_origins
                    .saturating_sub(facts.tier_b_origins.len()),
                possible: rule.min_evidence_types <= eligible_types.len(),
            })
            .collect();
        Self {
            endpoints: Default::default(),
            incumbents: Default::default(),
            support: Vec::new(),
            eligible_types,
            credited_types,
            origin_components: BTreeSet::new(),
            alternatives,
            trade_name_only,
            hard_stop: facts
                .ambiguous_suffix_match
                .then(|| "unambiguous_incumbent_after_strip_legal_suffix".into()),
        }
    }

    pub(super) fn qualifies(&self) -> bool {
        !self.trade_name_only && self.alternatives.iter().any(Alternative::satisfied)
    }

    pub(super) fn missing(&self) -> &str {
        if let Some(stop) = &self.hard_stop {
            stop
        } else if self.trade_name_only && self.alternatives.iter().any(Alternative::satisfied) {
            "trade_name_only"
        } else if self
            .alternatives
            .iter()
            .all(|a| !a.missing_required.is_empty())
        {
            "required_evidence_type"
        } else if self
            .alternatives
            .iter()
            .any(|a| a.missing_required.is_empty() && a.additional_types == 0)
        {
            "second_lineage"
        } else {
            "second_evidence_type"
        }
    }

    /// Union of useful next kinds. Each alternative retains its own thresholds.
    pub fn needed_kinds(&self) -> Vec<String> {
        if self.hard_stop.is_some() {
            return Vec::new();
        }
        self.eligible_types
            .iter()
            .filter(|kind| {
                self.alternatives.iter().any(|a| {
                    a.possible
                        && (a.missing_required.contains(kind)
                            || a.additional_origins > 0
                            || self.trade_name_only
                            || (a.additional_types > a.missing_required.len()
                                && !self.credited_types.contains(kind)))
                })
            })
            .cloned()
            .collect()
    }
}
