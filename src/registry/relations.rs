use crate::{
    Refusal,
    registry_lint::{normalize_grain, relation_grain},
    temporal::relation::{DirectedRelationFact, RelationEndpoint},
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// A directed endpoint is local only within its registry and grain. Dated
/// succession is deliberately absent from the identity redirect table.
pub(crate) struct Bindings {
    registry: String,
    grain: String,
    ids: BTreeSet<String>,
    redirects: BTreeMap<String, BTreeSet<String>>,
}

impl Bindings {
    pub(crate) fn set_initial_grain(&mut self, grain: &str) {
        if self.grain.is_empty() {
            self.grain = normalize_grain(grain);
        }
    }
    pub(crate) fn include_ids<'a>(&mut self, ids: impl Iterator<Item = &'a String>) {
        self.ids.extend(ids.cloned());
    }
    pub(crate) fn new<'a>(
        registry: &str,
        grain: &str,
        rows: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
    ) -> Self {
        let mut result = Self {
            registry: registry.to_owned(),
            grain: normalize_grain(grain),
            ids: BTreeSet::new(),
            redirects: BTreeMap::new(),
        };
        for (id, input, rule) in rows {
            result.ids.insert(id.to_string());
            if rule == super::correct::SUPERSEDED_ID_ALIAS {
                result
                    .redirects
                    .entry(input.into())
                    .or_default()
                    .insert(id.into());
            }
        }
        result
    }

    pub(crate) fn load(root: &Path) -> Result<Self, Refusal> {
        let (_, meta, files) = super::load_registry_definition(root)
            .map_err(|e| Refusal::bad_registry(&root.display().to_string(), &e.to_string()))?;
        let bytes = std::fs::read(root.join("registry.json"))
            .map_err(|e| super::add_entry::io_refusal(root, e))?;
        let value: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|e| Refusal::bad_registry(&root.display().to_string(), &e.to_string()))?;
        let rows = files.iter().flat_map(|f| f.entries.iter());
        let grain = value["grain"]
            .as_str()
            .or_else(|| rows.clone().next().map(|e| e.canonical_type.as_str()))
            .unwrap_or_default();
        Ok(Self::new(
            &meta.id,
            grain,
            rows.map(|e| {
                (
                    e.canonical_id.as_str(),
                    e.input.as_str(),
                    e.rule_id.as_str(),
                )
            }),
        ))
    }

    fn qualified<'a>(&'a self, endpoint: &'a RelationEndpoint) -> (&'a str, &'a str) {
        let raw = endpoint.identity_id.as_str();
        if self.ids.contains(raw) || self.redirects.contains_key(raw) {
            return (&self.registry, raw);
        }
        raw.split_once(':').unwrap_or((&self.registry, raw))
    }
    pub(crate) fn is_local(&self, endpoint: &RelationEndpoint) -> bool {
        relation_grain(&endpoint.entity_type) == self.grain
            && self.qualified(endpoint).0 == self.registry
    }
    pub(crate) fn resolve(&self, endpoint: &RelationEndpoint) -> Result<String, &'static str> {
        let (_, mut id) = self.qualified(endpoint);
        if id.trim().is_empty() {
            return Err("relation_endpoint_unknown");
        }
        if !self.is_local(endpoint) {
            return Ok(id.into());
        }
        let mut seen = BTreeSet::new();
        while let Some(targets) = self.redirects.get(id) {
            if targets.len() != 1 {
                return Err("relation_endpoint_ambiguous");
            }
            if !seen.insert(id) {
                return Err("relation_redirect_cycle");
            }
            id = targets.first().expect("one target");
        }
        if !self.ids.contains(id) {
            return Err("relation_endpoint_unknown");
        }
        Ok(id.to_string())
    }
    pub(crate) fn validate(&self, fact: &DirectedRelationFact) -> Result<(), &'static str> {
        let subject = self.resolve(&fact.subject)?;
        let object = self.resolve(&fact.object)?;
        if subject == object
            && self.qualified(&fact.subject).0 == self.qualified(&fact.object).0
            && relation_grain(&fact.subject.entity_type) == relation_grain(&fact.object.entity_type)
        {
            return Err("relation_self_loop");
        }
        Ok(())
    }
    pub(crate) fn check(
        &self,
        root: &Path,
        fact: &DirectedRelationFact,
        line: usize,
    ) -> Result<(), Refusal> {
        self.validate(fact).map_err(|code|super::add_entry::bad_registry_refusal(root,"Invalid directed relation",
            json!({"reason":code,"line":line,"relation_id":fact.relation_id,"writes_performed":false}),
            "Review the affected relationship with canon registry correct"))
    }
    pub(crate) fn registry_id<'a>(&'a self, endpoint: &'a RelationEndpoint) -> &'a str {
        self.qualified(endpoint).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temporal::relation::{CoreEntityTypeClass, RelationEntityTypeRef};
    #[test]
    fn only_scoped_redirects_resolve_and_ambiguous_or_cyclic_targets_fail_closed() {
        let alias = super::super::correct::SUPERSEDED_ID_ALIAS;
        let bindings = Bindings::new(
            "book",
            "organisation",
            [
                ("C", "B", alias),
                ("B", "A", alias),
                ("C", "X", alias),
                ("D", "X", alias),
                ("U", "V", alias),
                ("V", "U", alias),
            ]
            .into_iter(),
        );
        let endpoint = |id: &str| RelationEndpoint {
            identity_id: id.into(),
            entity_type: RelationEntityTypeRef::Core {
                class: CoreEntityTypeClass::Organization,
            },
        };
        assert_eq!(bindings.resolve(&endpoint("book:A")).unwrap(), "C");
        assert_eq!(bindings.resolve(&endpoint("other:A")).unwrap(), "A");
        assert_eq!(
            bindings.resolve(&endpoint("X")),
            Err("relation_endpoint_ambiguous")
        );
        assert_eq!(
            bindings.resolve(&endpoint("V")),
            Err("relation_redirect_cycle")
        );
        assert_eq!(
            bindings.resolve(&endpoint("H")),
            Err("relation_endpoint_unknown")
        );
        let mut external = endpoint("A");
        external.entity_type = RelationEntityTypeRef::Core {
            class: CoreEntityTypeClass::Person,
        };
        assert_eq!(bindings.resolve(&external).unwrap(), "A");
    }
}
