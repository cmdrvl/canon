#![forbid(unsafe_code)]

//! A reviewed `distinct` on two entities that share an authoritative key.
//!
//! The review settles who is who: the component is split along the reviewed
//! cannot-links, and the shared key value stops being identity evidence for
//! either side. Nothing is assigned by guess: a component is split only when
//! reviewed decisions place every member, and otherwise stays the
//! contradiction it was.

use super::{DISTINCT_TYPES, EdgeFacts, Node, basis_string, node_entity_type, ordered_pair};
use crate::entity::evidence_ir::{EvidenceAuthorityBasis, EvidenceExtensionValue, EvidenceRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A key value a reviewed `distinct` showed to be carried by two different
/// entities. Solve derives no edge from it and commit writes no alias for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSolveAmbiguousKey {
    pub entity_type: String,
    pub namespace: String,
    pub value: String,
    /// The spellings the review separated, where this session or the
    /// registry's memory names them.
    pub surfaces: Vec<String>,
    /// `asserted_by` of the reviewed `distinct` decisions.
    pub decided_by: Vec<String>,
    /// The reviewed decisions in this session; empty when the registry's memory
    /// of an earlier session is what says the value is ambiguous.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct AmbiguityFacts {
    pub(super) surfaces: BTreeSet<String>,
    pub(super) decided_by: BTreeSet<String>,
    pub(super) evidence_ids: BTreeSet<String>,
}

/// (entity type, namespace, value) to what says it is ambiguous.
pub(super) type Ambiguities = BTreeMap<(String, String, String), AmbiguityFacts>;

pub(super) fn ambiguous_key_rows(ambiguities: Ambiguities) -> Vec<SessionSolveAmbiguousKey> {
    ambiguities
        .into_iter()
        .map(
            |((entity_type, namespace, value), facts)| SessionSolveAmbiguousKey {
                entity_type,
                namespace,
                value,
                surfaces: facts.surfaces.into_iter().collect(),
                decided_by: facts.decided_by.into_iter().collect(),
                evidence_ids: facts.evidence_ids.into_iter().collect(),
            },
        )
        .collect()
}

#[derive(Debug, Clone, Default)]
struct ReviewedDistinct {
    decided_by: BTreeSet<String>,
    evidence_ids: BTreeSet<String>,
}

/// What reviewers decided, by node pair.
#[derive(Debug, Default)]
pub(super) struct Reviews {
    distinct: BTreeMap<(String, String), ReviewedDistinct>,
    same: BTreeSet<(String, String)>,
}

impl Reviews {
    pub(super) fn record(&mut self, record: &EvidenceRecord, left: &str, right: &str) {
        match record.operator.operator_id.as_str() {
            "distinct"
                if record.authority_basis == Some(EvidenceAuthorityBasis::ReviewedConstraint) =>
            {
                let decision = self.distinct.entry(ordered_pair(left, right)).or_default();
                decision.decided_by.insert(decided_by(record));
                decision.evidence_ids.insert(record.evidence_id.clone());
            }
            "asserted_alias" if basis_string(record, "session_review") == Some("reviewed") => {
                self.same.insert(ordered_pair(left, right));
            }
            _ => {}
        }
    }
}

pub(super) fn decided_by(record: &EvidenceRecord) -> String {
    record
        .extensions
        .iter()
        .find_map(|extension| match extension.payload.get("asserted_by")? {
            EvidenceExtensionValue::String(value) => Some(value.clone()),
            _ => None,
        })
        .or_else(|| {
            record
                .provenance
                .first()
                .map(|provenance| provenance.source_id.clone())
        })
        .unwrap_or_default()
}

pub(super) enum Settlement {
    Split {
        /// Node keys of each entity, in node-key order.
        sides: Vec<Vec<String>>,
        ambiguities: Ambiguities,
    },
    /// A reviewed pair shares a value a registry already answers by exact
    /// lookup, so splitting here would leave it resolving to one side.
    HeldByRegistry,
}

/// Settle one component, or `None` when it stays as it is.
pub(super) fn settle(
    member_keys: &[String],
    nodes: &BTreeMap<String, Node>,
    reviews: &Reviews,
    edge_facts: &BTreeMap<(String, String), EdgeFacts>,
    same_node_distinct: &BTreeSet<String>,
    is_authoritative: impl Fn(&str) -> bool,
    held_by_registry: &BTreeSet<(String, String, String)>,
) -> Option<Settlement> {
    let is_member = |key: &String| member_keys.binary_search(key).is_ok();
    let decisions = reviews
        .distinct
        .iter()
        .filter(|((left, right), _)| is_member(left) && is_member(right))
        .collect::<Vec<_>>();
    if decisions.is_empty()
        || member_keys
            .iter()
            .any(|key| same_node_distinct.contains(key))
    {
        return None;
    }

    // Members a reviewed decision calls the same are one side.
    let mut side_of = member_keys
        .iter()
        .enumerate()
        .map(|(index, key)| (key.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for (left, right) in &reviews.same {
        let (Some(&left), Some(&right)) = (side_of.get(left.as_str()), side_of.get(right.as_str()))
        else {
            continue;
        };
        if left != right {
            let (keep, drop) = (left.min(right), left.max(right));
            for side in side_of.values_mut().filter(|side| **side == drop) {
                *side = keep;
            }
        }
    }

    // A decision against a side's own members means the reviews disagree.
    let mut separated = BTreeSet::new();
    for ((left, right), _) in &decisions {
        let (left, right) = (side_of[left.as_str()], side_of[right.as_str()]);
        if left == right {
            return None;
        }
        separated.insert((left.min(right), left.max(right)));
    }
    // Any veto inside a side stands: a reviewed alias does not override it.
    if edge_facts.values().any(|facts| {
        is_member(&facts.left)
            && is_member(&facts.right)
            && side_of[facts.left.as_str()] == side_of[facts.right.as_str()]
            && facts
                .evidence_types
                .iter()
                .any(|kind| DISTINCT_TYPES.contains(&kind.as_str()))
    }) {
        return None;
    }
    let mut ambiguities = Ambiguities::new();
    for ((left, right), decision) in &decisions {
        let (Some(left_node), Some(right_node)) = (nodes.get(left), nodes.get(right)) else {
            continue;
        };
        for (namespace, values) in &left_node.observed_keys {
            if !is_authoritative(namespace) {
                continue;
            }
            let Some(others) = right_node.observed_keys.get(namespace) else {
                continue;
            };
            for value in values.intersection(others) {
                let facts = ambiguities
                    .entry((node_entity_type(left), namespace.clone(), value.clone()))
                    .or_default();
                facts.surfaces.insert(left_node.surface.clone());
                facts.surfaces.insert(right_node.surface.clone());
                facts.decided_by.extend(decision.decided_by.iter().cloned());
                facts
                    .evidence_ids
                    .extend(decision.evidence_ids.iter().cloned());
            }
        }
    }
    if ambiguities.is_empty() {
        return None;
    }
    if ambiguities.keys().any(|key| held_by_registry.contains(key)) {
        return Some(Settlement::HeldByRegistry);
    }
    // Every two sides need their own decision; otherwise some member's side is
    // not determined.
    let side_ids = side_of.values().copied().collect::<BTreeSet<_>>();
    if separated.len() != side_ids.len() * (side_ids.len() - 1) / 2 {
        return None;
    }

    let sides = side_ids
        .into_iter()
        .map(|side| {
            member_keys
                .iter()
                .filter(|key| side_of[key.as_str()] == side)
                .cloned()
                .collect()
        })
        .collect();
    Some(Settlement::Split { sides, ambiguities })
}
