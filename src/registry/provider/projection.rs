//! Offline admission of frozen facts. Only admitted rows enter session input.
use super::{
    ProviderSchema,
    frozen::{self, Outcome, Projection, VerifiedPackage},
};
use crate::{
    entity::session::merge_origin_components,
    keys::KeyNamespace,
    provider_sdk::{
        ProviderFactRecord, ProviderSdkError, ProviderSdkErrorCode as Code, ProviderSdkResult,
    },
    session::provider_observation,
    witness::hash_bytes,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub(super) fn schema() -> ProviderSchema {
    ProviderSchema {
        id: "frozen".into(),
        name: "Frozen evidence".into(),
        description: "Interpret verified local provider facts against filing observations".into(),
        seed_columns: vec![],
        id_types: vec![],
        id_type_inference: BTreeMap::new(),
        options: vec![],
        mutual_exclusions: vec![],
        interval_encoding: None,
        examples: vec![],
    }
}

#[derive(Serialize)]
pub(crate) struct Report {
    version: &'static str,
    bindings: Value,
    matches: Vec<Value>,
    selected: usize,
    withheld: BTreeMap<&'static str, usize>,
    pub(crate) observations: Vec<Value>,
    pub(crate) evidence: Vec<Value>,
}

fn jsonl(rows: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut bytes, row).expect("JSON values serialize to memory");
        bytes.push(b'\n');
    }
    bytes
}

/// Recheck the staged report and both exact JSONL streams against a fresh
/// offline interpretation before passing any of them to session intake.
pub fn verify(
    manifest: &Path,
    profile: &Path,
    filings: &Path,
    report: &[u8],
    observations: &[u8],
    evidence: &[u8],
) -> ProviderSdkResult<()> {
    let expected = project(manifest, profile, filings)?;
    if serde_json::from_slice::<Value>(report).ok() != serde_json::to_value(&expected).ok()
        || jsonl(&expected.observations) != observations
        || jsonl(&expected.evidence) != evidence
    {
        return Err(ProviderSdkError::new(
            Code::DigestMismatch,
            "staged evidence differs from verified projection",
        ));
    }
    Ok(())
}

type Origins = BTreeSet<String>;

fn origins(row: &Value) -> Origins {
    let ancestry = &row["source"]["ancestry"];
    if ancestry["status"] != "known" {
        return Origins::new();
    }
    ancestry["origin_source_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_owned())
        .collect()
}

fn read_filings(bytes: &[u8]) -> ProviderSdkResult<BTreeMap<String, Value>> {
    let invalid = || {
        ProviderSdkError::new(
            Code::ArtifactContract,
            "invalid or duplicate filing observation",
        )
    };
    let mut rows = BTreeMap::new();
    for (i, line) in std::str::from_utf8(bytes)
        .map_err(|_| invalid())?
        .lines()
        .enumerate()
    {
        if line.trim().is_empty() {
            continue;
        }
        let row = provider_observation(line, i + 1).ok_or_else(invalid)?;
        let id = row["obs_id"].as_str().ok_or_else(invalid)?.to_owned();
        if rows.insert(id, row).is_some() {
            return Err(invalid());
        }
    }
    Ok(rows)
}

struct Cut<'a> {
    package: &'a VerifiedPackage,
    mapping: &'a Projection,
    connected: Origins,
    surfaces: BTreeMap<&'a str, usize>,
    candidates: BTreeMap<&'a str, Vec<&'a ProviderFactRecord>>,
}

impl Cut<'_> {
    fn admit(
        &self,
        filing: &Value,
        candidates: &[&ProviderFactRecord],
    ) -> Result<(Value, Value), &'static str> {
        let input = &self.package.input;
        let mapping = self.mapping;
        if !input.complete || !self.package.package.quarantined_rows.is_empty() {
            return Err("incomplete");
        }
        if filing["entity_type"] != input.grain {
            return Err("grain_mismatch");
        }
        if filing["context"]["scope"] != input.scope {
            return Err("scope_mismatch");
        }
        if filing["attrs"]["as_of"] != input.as_of {
            return Err("stale");
        }
        let fact = match candidates {
            [] => return Err("missing"),
            [fact] => fact,
            _ => return Err("ambiguous"),
        };
        let fields = &fact.fields;
        if fields.get("veto").map(String::as_str) != Some("false") {
            return Err("vetoed");
        }
        if fields.get("as_of") != Some(&input.as_of) {
            return Err("stale");
        }
        if fields.get("identifier_namespace") != Some(&mapping.namespace) {
            return Err("namespace_mismatch");
        }
        let surface = fields
            .get(&mapping.surface_field)
            .filter(|s| !s.trim().is_empty())
            .ok_or("missing_surface")?;
        let own_surface = usize::from(filing["surface"] == surface.trim());
        if self
            .surfaces
            .get(surface.trim())
            .copied()
            .unwrap_or_default()
            > own_surface
        {
            return Err("surface_conflict");
        }
        let value = fields.get("value").ok_or("missing_key")?;
        let key = KeyNamespace::from_name(&mapping.namespace)
            .canonicalise(value)
            .map_err(|_| "invalid_key")?;
        let origins = origins(filing);
        if origins.is_empty() {
            return Err("unknown_ancestry");
        }
        if !self.connected.is_disjoint(&origins) {
            return Err("shared_origin");
        }
        let mut keys = json!({});
        let mut basis = json!({
            "match_field": mapping.match_field, "match_value": fields[&mapping.match_field],
            "profile_blake3": input.profile_blake3, "source_digest": fact.source_digest,
            "fact_key": fact.fact_key, "as_of":input.as_of, "scope":input.scope
        });
        let kind = if let Some(existing) = filing["keys"].get(&mapping.namespace) {
            if existing.as_str() != Some(key.as_str()) {
                return Err("key_mismatch");
            }
            keys[&mapping.namespace] = json!(key);
            basis["namespace"] = json!(mapping.namespace);
            basis["value"] = json!(key);
            "same_key"
        } else {
            "attribute_agreement"
        };
        let locator = &fact.locator;
        let source = json!({
            "channel":"frozen", "id":input.source_manifest.source_id,
            "lineage":input.source_manifest.source_id,
            "ancestry":{"status":"known","origin_source_ids":input.origin_ids},
            "locator":format!("{}#{}:{}",locator.source_path,locator.record_ordinal,locator.field_path.as_deref().unwrap_or_default()),
            "raw_locator":locator, "content_hash":fact.source_digest,
            "source_revision":input.source_manifest.source_revision,
            "manifest_blake3":self.package.manifest_digest, "profile_blake3":input.profile_blake3,
            "fact_key":fact.fact_key, "producer":input.provider_manifest.provider_id
        });
        let id = format!(
            "frozen:{}",
            hash_bytes(&serde_json::to_vec(&source).expect("source serializes"))
        );
        let observation = json!({
            "obs_id":id,"entity_type":input.grain,"surface":surface,"keys":keys,
            "attrs":{(mapping.match_field.clone()):fields[&mapping.match_field],"as_of":input.as_of},
            "context":{"scope":input.scope},"source":source
        });
        let assertion = json!({
            "type":kind, "left":filing["obs_id"], "right":id, "basis":basis,
            "source":source,"asserted_by":"script:canon.frozen"
        });
        Ok((observation, assertion))
    }
}

pub(crate) fn project(
    manifest: &Path,
    profile: &Path,
    filings: &Path,
) -> ProviderSdkResult<Report> {
    let Outcome::Complete(package) = frozen::read(manifest, profile, None, None)? else {
        return Err(ProviderSdkError::new(
            Code::CheckpointConflict,
            "incomplete verification",
        ));
    };
    if package.input.delta.is_some() {
        return Err(ProviderSdkError::new(
            Code::CheckpointConflict,
            "a delta requires its pinned base snapshot",
        ));
    }
    let mapping = package
        .projection
        .as_ref()
        .filter(|m| {
            !m.namespace.is_empty()
                && m.namespace == m.namespace.trim().to_ascii_lowercase()
                && !m.match_field.trim().is_empty()
                && !m.surface_field.trim().is_empty()
                && m.match_field != "as_of"
        })
        .ok_or_else(|| {
            ProviderSdkError::new(
                Code::CompatibilityPolicy,
                "missing or invalid projection profile",
            )
        })?;
    let bytes = frozen::bounded_bytes(filings)?;
    let rows = read_filings(&bytes)?;
    let provider_origins: Origins = package
        .input
        .origin_ids
        .iter()
        .map(|s| s.trim().to_owned())
        .collect();
    let mut components = BTreeSet::from([provider_origins.clone()]);
    for row in rows.values() {
        let ids = origins(row);
        if !ids.is_empty() {
            merge_origin_components(&mut components, BTreeSet::from([ids]));
        }
    }
    let connected = components
        .into_iter()
        .find(|ids| !ids.is_disjoint(&provider_origins))
        .expect("provider component");
    let mut cut = Cut {
        package: &package,
        mapping,
        connected,
        surfaces: BTreeMap::new(),
        candidates: BTreeMap::new(),
    };
    for surface in rows.values().filter_map(|r| r["surface"].as_str()) {
        *cut.surfaces.entry(surface).or_default() += 1;
    }
    for fact in &package.package.facts {
        if let Some(value) = fact
            .fields
            .get(&mapping.match_field)
            .filter(|s| !s.trim().is_empty())
        {
            cut.candidates.entry(value).or_default().push(fact);
        }
    }
    // Two different candidates for the same new surface would merge at
    // intake even if each filing has a unique match. Withhold both.
    let mut projected_surfaces = BTreeMap::new();
    let mut matches = Vec::new();
    let mut observations = BTreeMap::new();
    let mut evidence = Vec::new();
    let mut withheld = BTreeMap::new();
    let mut admitted = Vec::new();
    for (id, filing) in &rows {
        let candidates = filing["attrs"][&mapping.match_field]
            .as_str()
            .and_then(|v| cut.candidates.get(v))
            .map_or(&[][..], Vec::as_slice);
        let alternatives: Vec<_> = candidates
            .iter()
            .map(|fact| {
                json!({
                    "fact_key":fact.fact_key,"value":fact.fields.get("value"),
                    "surface":fact.fields.get(&mapping.surface_field),
                    "locator":fact.locator,"source_digest":fact.source_digest
                })
            })
            .collect();
        let projection = cut.admit(filing, candidates);
        if let Ok((observation, _)) = &projection {
            let surface = observation["surface"]
                .as_str()
                .expect("generated surface")
                .trim();
            let ids = projected_surfaces
                .entry(surface.to_owned())
                .or_insert_with(BTreeSet::new);
            ids.insert(
                observation["obs_id"]
                    .as_str()
                    .expect("generated id")
                    .to_owned(),
            );
        }
        admitted.push((id, alternatives, projection));
    }
    for (id, alternatives, projection) in admitted {
        let reason = match projection {
            Ok((observation, _))
                if projected_surfaces[observation["surface"]
                    .as_str()
                    .expect("generated surface")
                    .trim()]
                .len()
                    > 1 =>
            {
                *withheld.entry("surface_conflict").or_default() += 1;
                "surface_conflict"
            }
            Ok((observation, assertion)) => {
                let obs_id = observation["obs_id"].as_str().expect("generated id");
                if rows.contains_key(obs_id)
                    || provider_observation(&observation.to_string(), 1).is_none()
                {
                    return Err(ProviderSdkError::new(
                        Code::ArtifactContract,
                        "invalid or conflicting projected observation",
                    ));
                }
                observations.insert(obs_id.to_owned(), observation);
                evidence.push(assertion);
                "selected"
            }
            Err(reason) => {
                *withheld.entry(reason).or_default() += 1;
                reason
            }
        };
        matches.push(json!({"filing":id,"reason":reason,"alternatives":alternatives}));
    }
    let observations: Vec<_> = observations.into_values().collect();
    let bindings = json!({
        "input_manifest":package.manifest_digest,"profile":package.input.profile_blake3,
        "filings":hash_bytes(&bytes),"observations":hash_bytes(&jsonl(&observations)),
        "evidence":hash_bytes(&jsonl(&evidence))
    });
    Ok(Report {
        version: "canon.provider.search_evidence.v1",
        bindings,
        matches,
        selected: evidence.len(),
        withheld,
        observations,
        evidence,
    })
}
