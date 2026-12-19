#![forbid(unsafe_code)]

//! Single-valued key checks for the existing session graph. A witness is
//! evidence about a particular observation, never an edge of its own.

use super::{Node, Observation, SessionRules, canonical_key_namespace, canonical_key_value};
use crate::{Refusal, registry};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedKey {
    pub namespace: String,
    pub value: String,
}

#[derive(Default)]
struct HeldKey {
    values: BTreeSet<String>,
    // None if even one alias lacks the pairing or disagrees with the others.
    shared: Option<SharedKey>,
}

#[derive(Default)]
pub(super) struct IncumbentPairs {
    // Same kind-qualified ID as incumbent_keys, then constrained namespace.
    by_id: BTreeMap<String, BTreeMap<String, HeldKey>>,
}

impl IncumbentPairs {
    /// The lookup index deliberately has no provenance columns. Consult the
    /// original mappings only for an opted-in rule and relevant incumbents.
    pub(super) fn load(
        &mut self,
        path: &Path,
        kind: &str,
        keys: &BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
        rules: &SessionRules,
    ) -> Result<(), Refusal> {
        let constrained = rules
            .key_rules
            .iter()
            .filter_map(|(name, rule)| rule.unless_shared_key.as_deref().map(|w| (name, w)))
            .collect::<BTreeMap<_, _>>();
        if constrained.is_empty()
            || !keys
                .values()
                .any(|held| constrained.keys().any(|k| held.contains_key(*k)))
        {
            return Ok(());
        }
        #[derive(Deserialize)]
        struct Alias<'a> {
            canonical_id: String,
            rule_id: String,
            input: String,
            #[serde(borrow)]
            session_authority: Option<&'a RawValue>,
        }
        #[derive(Deserialize)]
        struct Authority {
            closure_hash: String,
            shared_key: SharedKey,
        }
        let bad = |error: String| Refusal::bad_registry(&path.display().to_string(), &error);
        for file in registry::discover_mapping_file_paths(path).map_err(|e| bad(e.to_string()))? {
            let bytes = fs::read(&file).map_err(|e| bad(e.to_string()))?;
            let aliases: Vec<Alias> =
                serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
            for alias in aliases {
                let Some(name) = alias.rule_id.strip_prefix("SESSION_KEY_") else {
                    continue;
                };
                let name = canonical_key_namespace(name);
                let Some(&witness) = constrained.get(&name) else {
                    continue;
                };
                let id = format!("{kind}\0{}", alias.canonical_id);
                let Some(held) = keys.get(&id) else { continue };
                let Some(value) = canonical_key_value(&name, &alias.input) else {
                    continue;
                };
                let shared = alias
                    .session_authority
                    .and_then(|raw| serde_json::from_str::<Authority>(raw.get()).ok())
                    .filter(|authority| !authority.closure_hash.is_empty())
                    .map(|authority| authority.shared_key)
                    .filter(|pair| {
                        pair.namespace == witness
                            && held
                                .get(witness)
                                .is_some_and(|values| values.contains(&pair.value))
                    });
                let key = self.by_id.entry(id).or_default().entry(name).or_default();
                if key.values.is_empty() {
                    key.shared = shared;
                } else if key.shared != shared {
                    key.shared = None;
                }
                key.values.insert(value);
            }
        }
        Ok(())
    }
}

pub(super) struct Checks<'a> {
    pub rules: &'a SessionRules,
    pub observations: &'a BTreeMap<String, Observation>,
    pub incumbents: &'a IncumbentPairs,
}

impl Checks<'_> {
    /// A split can strip a contested value after ingestion. A stripped
    /// witness cannot justify the surviving keys on either side.
    fn shared(&self, nodes: &[&Node], key: &str, witness: &str) -> Option<SharedKey> {
        let mut common = None;
        for node in nodes {
            let Some(values) = node.observed_keys.get(key) else {
                continue;
            };
            for id in &node.observation_ids {
                let row = &self.observations.get(id)?.keys;
                if !row.get(key).is_some_and(|value| values.contains(value)) {
                    continue;
                }
                let value = row.get(witness)?;
                if value.is_empty()
                    || !node.observed_keys.get(witness)?.contains(value)
                    || common.is_some_and(|prior| prior != value)
                {
                    return None;
                }
                common = Some(value);
            }
        }
        Some(SharedKey {
            namespace: witness.to_owned(),
            value: common?.clone(),
        })
    }

    pub(super) fn pairings(&self, nodes: &[&Node]) -> BTreeMap<String, SharedKey> {
        self.rules
            .key_rules
            .iter()
            .filter_map(|(name, rule)| {
                let pair = self.shared(nodes, name, rule.unless_shared_key.as_deref()?)?;
                Some((name.clone(), pair))
            })
            .collect()
    }

    pub(super) fn conflict(&self, nodes: &[&Node]) -> bool {
        self.rules.key_rules.iter().any(|(name, rule)| {
            if !rule.single_valued {
                return false;
            }
            let mut observed = nodes
                .iter()
                .filter_map(|node| node.observed_keys.get(name))
                .flatten();
            let incumbent_conflict = nodes
                .iter()
                .any(|n| n.incumbent_key_conflicts.contains(name));
            let Some(first) = observed.next() else {
                return incumbent_conflict;
            };
            let multiple = observed.any(|value| value != first);
            let Some(witness) = &rule.unless_shared_key else {
                return multiple || incumbent_conflict;
            };
            if !multiple && !incumbent_conflict && self.incumbents.by_id.is_empty() {
                return false;
            }
            // Include IDs reached through key/alias endpoints even when the
            // new spelling itself has never appeared in the registry.
            let kind = nodes
                .iter()
                .flat_map(|n| &n.observation_ids)
                .find_map(|id| self.observations.get(id))
                .map(|o| &o.entity_type);
            let mut held = nodes.iter().filter_map(|n| {
                let id = n.incumbent_canonical_id.as_ref()?;
                self.incumbents
                    .by_id
                    .get(&format!("{}\0{id}", kind?))?
                    .get(name)
            });
            if incumbent_conflict && held.clone().next().is_none() {
                return true;
            }
            if !multiple
                && !incumbent_conflict
                && !held
                    .clone()
                    .any(|key| key.values.len() > 1 || !key.values.contains(first))
            {
                return false;
            }
            let Some(shared) = self.shared(nodes, name, witness) else {
                return true;
            };
            held.any(|key| key.shared.as_ref() != Some(&shared))
        })
    }
}
