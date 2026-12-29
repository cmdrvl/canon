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
    providers::reconcile::{
        ProviderNativeRecord, ProviderReconcileMapRef, ProviderReconcilePackage,
        ProviderReconcileReport, ProviderReconcileRunInput, ReconcileEvidenceKind,
        ReconcileReviewStateKind, reconcile_bounded,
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
    pub(super) version: &'static str,
    pub(super) bindings: Value,
    pub(super) matches: Vec<Value>,
    pub(super) selected: usize,
    pub(super) withheld: BTreeMap<&'static str, usize>,
    pub(crate) observations: Vec<Value>,
    pub(crate) evidence: Vec<Value>,
}

pub(super) fn jsonl(rows: &[Value]) -> Vec<u8> {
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

fn cited_source(package: &VerifiedPackage, fact: &ProviderFactRecord) -> (String, Value) {
    let input = &package.input;
    let locator = &fact.locator;
    let source = json!({
        "channel":"frozen", "id":input.source_manifest.source_id,
        "lineage":input.source_manifest.source_id,
        "ancestry":{"status":"known","origin_source_ids":input.origin_ids},
        "locator":format!("{}#{}:{}",locator.source_path,locator.record_ordinal,locator.field_path.as_deref().unwrap_or_default()),
        "raw_locator":locator, "content_hash":fact.source_digest,
        "source_revision":input.source_manifest.source_revision,
        "manifest_blake3":package.manifest_digest, "profile_blake3":input.profile_blake3,
        "fact_key":fact.fact_key, "producer":input.provider_manifest.provider_id
    });
    let id = format!(
        "frozen:{}",
        hash_bytes(&serde_json::to_vec(&source).expect("source serializes"))
    );
    (id, source)
}

/// The profile and manifest must be verified together. Only the declared
/// match field and the cited identifier are eligible as join keys.
pub struct FrozenSide<'a> {
    pub manifest: &'a Path,
    pub profile: &'a Path,
}

#[derive(Serialize)]
pub struct ReconciledEvidence {
    pub report: ProviderReconcileReport,
    pub withheld: BTreeMap<&'static str, usize>,
    pub observations: Vec<Value>,
    pub evidence: Vec<Value>,
}

struct Side {
    package: Box<VerifiedPackage>,
    records: Vec<ProviderNativeRecord>,
    facts: BTreeMap<String, Vec<usize>>,
}

impl Side {
    fn load(input: FrozenSide<'_>) -> ProviderSdkResult<Self> {
        let invalid = || {
            ProviderSdkError::new(
                Code::ArtifactContract,
                "invalid frozen reconciliation input",
            )
        };
        let Outcome::Complete(package) = frozen::read_indexed(input.manifest, input.profile)?
        else {
            return Err(invalid());
        };
        let manifest = &package.input;
        if matches!(
            manifest.profile_version.as_str(),
            super::sec_edgar::PROFILE_VERSION | super::gleif::PROFILE_VERSION
        ) {
            return Err(ProviderSdkError::new(
                Code::CompatibilityPolicy,
                "identity cuts require profile admission before reconciliation",
            ));
        }
        let profile = package.projection.as_ref().ok_or_else(invalid)?;
        if !manifest.complete
            || manifest.delta.is_some()
            || !package.package.quarantined_rows.is_empty()
            || profile.namespace.trim().is_empty()
            || profile.match_field.trim().is_empty()
            || matches!(
                profile.match_field.as_str(),
                "as_of"
                    | "native_id"
                    | "jurisdiction"
                    | "veto"
                    | "record_id"
                    | "source_record_id"
                    | "identifier_namespace"
                    | "value"
                    | "operation"
                    | "effective_from"
                    | "effective_to"
                    | "start_bound"
                    | "end_bound"
            )
            || profile.match_field == profile.surface_field
        {
            return Err(invalid());
        }
        let mut records = Vec::new();
        let mut facts = BTreeMap::<String, Vec<usize>>::new();
        for (index, fact) in package.package.facts.iter().enumerate() {
            let fields = &fact.fields;
            if fields.get("identifier_namespace") != Some(&profile.namespace)
                || fields.get("operation").is_some_and(|op| op != "upsert")
                || fields.get("as_of") != Some(&manifest.as_of)
                || fields
                    .get("veto")
                    .is_none_or(|v| !matches!(v.as_str(), "true" | "false"))
            {
                return Err(invalid());
            }
            let value = fields.get("value").ok_or_else(invalid)?;
            let key = KeyNamespace::from_name(&profile.namespace)
                .canonicalise(value)
                .map_err(|_| invalid())?;
            let mut declared = BTreeMap::new();
            for field in [profile.match_field.as_str(), "jurisdiction"] {
                if let Some(value) = fields.get(field) {
                    declared.insert(field.to_owned(), value.clone());
                }
            }
            facts.entry(key.clone()).or_default().push(index);
            records.push(ProviderNativeRecord {
                provider_id: manifest.provider_manifest.provider_id.clone(),
                // Reconciliation maps use opaque, namespaced references.
                // Session observations retain the profile's original key name.
                native_namespace: format!("key:{}", profile.namespace),
                native_id: key,
                scope_id: format!("scope:{}", manifest.scope),
                object_type_ref: format!("grain:{}", manifest.grain),
                observed_at: manifest.as_of.clone(),
                fields: declared,
            });
        }
        Ok(Self {
            package,
            records,
            facts,
        })
    }

    fn observation(
        &self,
        key: &str,
        index: usize,
    ) -> Result<(Value, &ProviderFactRecord), &'static str> {
        let fact = &self.package.package.facts[index];
        let profile = self
            .package
            .projection
            .as_ref()
            .expect("verified projection");
        if fact.fields["veto"] != "false" {
            return Err("vetoed");
        }
        let surface = fact
            .fields
            .get(&profile.surface_field)
            .filter(|v| !v.trim().is_empty())
            .ok_or("missing_surface")?;
        let (id, source) = cited_source(&self.package, fact);
        let input = &self.package.input;
        let observation = json!({
            "obs_id":id,"entity_type":input.grain,"surface":surface,"keys":{(profile.namespace.clone()):key},
            "attrs":{"as_of":input.as_of},"context":{"scope":input.scope},"source":source
        });
        if provider_observation(&observation.to_string(), 1).is_none() {
            return Err("invalid_observation");
        }
        Ok((observation, fact))
    }

    fn match_field(&self) -> &str {
        &self
            .package
            .projection
            .as_ref()
            .expect("verified projection")
            .match_field
    }

    fn is_native_field(&self, field: &str) -> bool {
        field == "native_id"
            || self.package.package.facts.iter().any(|fact| {
                fact.locator
                    .field_path
                    .as_deref()
                    .is_some_and(|path| path.strip_prefix('/').unwrap_or(path) == field)
            })
    }
}

fn period_of(
    fact: &ProviderFactRecord,
) -> Result<Option<crate::temporal::relation::TimeInterval>, &'static str> {
    let mut interval = json!({});
    for (field, target) in [
        ("effective_from", "start_at"),
        ("effective_to", "end_at"),
        ("start_bound", "start_bound"),
        ("end_bound", "end_bound"),
    ] {
        if let Some(value) = fact.fields.get(field) {
            interval[target] = if matches!(target, "start_at" | "end_at")
                && chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
            {
                json!(format!("{value}T00:00:00Z"))
            } else {
                json!(value)
            };
        }
    }
    if interval == json!({}) {
        return Ok(None);
    }
    crate::temporal::relation::parse_valid_time(&interval)
        .map(Some)
        .map_err(|_| "missing_or_invalid_period")
}

fn active(fact: &ProviderFactRecord, as_of: &str) -> Result<bool, &'static str> {
    use crate::temporal::relation::IntervalBoundary;
    let Some(period) = period_of(fact)? else {
        return Ok(true);
    };
    let day = format!("{as_of}T00:00:00Z");
    Ok(period.start_at.as_ref().is_none_or(|s| {
        s < &day || (s == &day && period.start_bound == IntervalBoundary::Inclusive)
    }) && period
        .end_at
        .as_ref()
        .is_none_or(|s| s > &day || (s == &day && period.end_bound == IntervalBoundary::Inclusive)))
}

/// Evidence-only output for session ingest and assert. A map may propose a
/// crosswalk, but only an independently shared normalized key is tier A.
pub fn reconcile_frozen(
    left: FrozenSide<'_>,
    right: FrozenSide<'_>,
    package: &ProviderReconcilePackage,
    maps: &[ProviderReconcileMapRef],
    max_fanout: usize,
) -> ProviderSdkResult<ReconciledEvidence> {
    let mut left = Side::load(left)?;
    let mut right = Side::load(right)?;
    let a = &left.package.input;
    let b = &right.package.input;
    if a.as_of != b.as_of
        || a.scope != b.scope
        || a.package_bindings != b.package_bindings
        || a.provider_manifest.provider_id == b.provider_manifest.provider_id
    {
        return Err(ProviderSdkError::new(
            Code::CompatibilityPolicy,
            "incompatible frozen cuts",
        ));
    }
    let shared = a
        .origin_ids
        .iter()
        .any(|id| b.origin_ids.iter().any(|other| id.trim() == other.trim()))
        || a.source_manifest.files.iter().any(|file| {
            b.source_manifest
                .files
                .iter()
                .any(|other| file.content_digest == other.content_digest)
        });
    let mut kinds = BTreeMap::new();
    for reference in maps {
        let map = crate::providers::reconcile::resolve_map_ref(package, reference)
            .map_err(|e| ProviderSdkError::new(Code::CompatibilityPolicy, e.to_string()))?;
        if map.left_provider_id != a.provider_manifest.provider_id
            || map.right_provider_id != b.provider_manifest.provider_id
            || !["native_id", left.match_field()].contains(&map.left_field_path.as_str())
            || !["native_id", right.match_field()].contains(&map.right_field_path.as_str())
            || (map.evidence_kind == ReconcileEvidenceKind::ProposedIdentity
                && map.left_namespace != map.right_namespace
                && left.is_native_field(&map.left_field_path)
                && right.is_native_field(&map.right_field_path))
        {
            return Err(ProviderSdkError::new(
                Code::CompatibilityPolicy,
                "map is outside the declared crosswalk",
            ));
        }
        kinds.insert(map.map_id, map.evidence_kind);
    }
    let report = reconcile_bounded(
        package,
        maps,
        &ProviderReconcileRunInput {
            as_of: a.as_of.clone(),
            left_records: std::mem::take(&mut left.records),
            right_records: std::mem::take(&mut right.records),
        },
        max_fanout,
    )
    .map_err(|e| ProviderSdkError::new(Code::CompatibilityPolicy, e.to_string()))?;
    let conflicts: BTreeSet<_> = report
        .review_states
        .iter()
        .flat_map(|review| &review.related_evidence_ids)
        .collect();
    // Unresolved alternatives carry no evidence IDs. A possible veto against
    // the same pair still blocks identity, even when the bucket overflowed.
    let mut contested = BTreeSet::new();
    let mut overflow = BTreeSet::new();
    for review in &report.review_states {
        if kinds[&review.map_id] == ReconcileEvidenceKind::ProposedIdentity {
            continue;
        }
        if review.state_kind == ReconcileReviewStateKind::FanoutExceeded {
            overflow.insert(&review.left.native_id);
        }
        for candidate in &review.right_candidates {
            contested.insert((&review.left.native_id, &candidate.native_id));
        }
    }
    let mut withheld = BTreeMap::new();
    let mut observations = BTreeMap::new();
    let mut evidence = Vec::new();
    for decision in &report.evidence {
        let admit = || -> Result<(Vec<Value>, Vec<Value>), &'static str> {
            if shared {
                return Err("shared_origin");
            }
            if conflicts.contains(&decision.evidence_id)
                || (decision.evidence_kind == ReconcileEvidenceKind::ProposedIdentity
                    && (overflow.contains(&decision.left.native_id)
                        || contested
                            .contains(&(&decision.left.native_id, &decision.right.native_id))))
            {
                return Err("conflicting_link");
            }
            let left_rows = &left.facts[&decision.left.native_id];
            let [right_row] = right.facts[&decision.right.native_id].as_slice() else {
                return Err("ambiguous");
            };
            if left_rows.len() > max_fanout {
                return Err("fanout_exceeded");
            }
            if left_rows.len() > 1
                && decision.evidence_kind != ReconcileEvidenceKind::ProposedRelationship
            {
                return Err("ambiguous");
            }
            let (second, right_fact) = right.observation(&decision.right.native_id, *right_row)?;
            let mut projected = vec![second.clone()];
            let mut assertions = Vec::new();
            let mut periods = BTreeSet::new();
            for &index in left_rows {
                let (first, fact) = left.observation(&decision.left.native_id, index)?;
                let original = &left.package.package.facts[left_rows[0]];
                if [left.match_field(), "jurisdiction"]
                    .iter()
                    .any(|field| fact.fields.get(*field) != original.fields.get(*field))
                    || projected
                        .get(1)
                        .is_some_and(|row| row["surface"] != first["surface"])
                {
                    return Err("ambiguous");
                }
                let mut basis = json!({"map_id":decision.map_id,"package_digest":report.package_digest,
                "evidence_id":decision.evidence_id,"match_value":decision.match_value,
                "left_source":first["source"],"right_source":second["source"]});
                let kind = match decision.evidence_kind {
                    ReconcileEvidenceKind::ProposedIdentity => {
                        if !active(fact, &a.as_of)? || !active(right_fact, &b.as_of)? {
                            return Err("outside_validity");
                        }
                        if a.grain != b.grain {
                            return Err("grain_mismatch");
                        }
                        if decision.left.native_namespace == decision.right.native_namespace {
                            if decision.left.native_id != decision.right.native_id {
                                return Err("key_mismatch");
                            }
                            basis["namespace"] = json!(
                                left.package
                                    .projection
                                    .as_ref()
                                    .expect("verified projection")
                                    .namespace
                            );
                            basis["value"] = json!(decision.left.native_id);
                            "same_key"
                        } else {
                            "attribute_agreement"
                        }
                    }
                    ReconcileEvidenceKind::ProposedRelationship => {
                        let relation = decision
                            .relationship_term_id
                            .as_deref()
                            .ok_or("missing_role")?
                            .rsplit(':')
                            .next()
                            .ok_or("missing_role")?;
                        if !matches!(
                            relation,
                            "parent_of"
                                | "ultimate_parent_of"
                                | "issued_by"
                                | "successor_of"
                                | "part_of"
                        ) {
                            return Err("unsupported_role");
                        }
                        if relation == "issued_by"
                            && !crate::session::issuer_grains(&a.grain, &b.grain)
                        {
                            return Err("grain_mismatch");
                        }
                        basis["relation"] = json!(relation);
                        basis["subject"] = first["obs_id"].clone();
                        let period = period_of(fact)?.ok_or("missing_or_invalid_period")?;
                        if !periods.insert(period.clone()) {
                            return Err("ambiguous");
                        }
                        basis["valid_time"] = json!(period);
                        "related"
                    }
                    ReconcileEvidenceKind::CannotLink => {
                        basis["authority"] = json!("authoritative_incompatibility");
                        "distinct"
                    }
                };
                let mut source = first["source"].clone();
                source["ancestry"]["origin_source_ids"] = json!(
                    a.origin_ids
                        .iter()
                        .chain(&b.origin_ids)
                        .collect::<BTreeSet<_>>()
                );
                let assertion = json!({"type":kind,"left":first["obs_id"],"right":second["obs_id"],
                "basis":basis,"source":source,"asserted_by":"script:canon.frozen"});
                projected.push(first);
                assertions.push(assertion);
            }
            Ok((projected, assertions))
        };
        match admit() {
            Err(reason) => *withheld.entry(reason).or_default() += 1,
            Ok((rows, assertions)) => {
                for row in rows {
                    observations.insert(
                        row["obs_id"].as_str().expect("generated ID").to_owned(),
                        row,
                    );
                }
                evidence.extend(assertions);
            }
        }
    }
    Ok(ReconciledEvidence {
        report,
        withheld,
        observations: observations.into_values().collect(),
        evidence,
    })
}

pub(super) fn origins(row: &Value) -> Origins {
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

pub(super) fn read_filings(bytes: &[u8]) -> ProviderSdkResult<BTreeMap<String, Value>> {
    read_filings_for_namespace(bytes, None).map(|(rows, _)| rows)
}

pub(super) fn read_filings_for_namespace(
    bytes: &[u8],
    namespace: Option<&str>,
) -> ProviderSdkResult<(BTreeMap<String, Value>, BTreeSet<String>)> {
    let invalid = || {
        ProviderSdkError::new(
            Code::ArtifactContract,
            "invalid or duplicate filing observation",
        )
    };
    let mut rows = BTreeMap::new();
    let mut bad_keys = BTreeSet::new();
    for (i, line) in std::str::from_utf8(bytes)
        .map_err(|_| invalid())?
        .lines()
        .enumerate()
    {
        if line.trim().is_empty() {
            continue;
        }
        let (row, warnings) =
            crate::session::provider_observation_with_warnings(line, i + 1).ok_or_else(invalid)?;
        let id = row["obs_id"].as_str().ok_or_else(invalid)?.to_owned();
        for warning in warnings {
            if Some(warning.namespace.as_str()) != namespace {
                return Err(invalid());
            }
            bad_keys.insert(id.clone());
        }
        if rows.insert(id, row).is_some() {
            return Err(invalid());
        }
    }
    Ok((rows, bad_keys))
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
        let (id, source) = cited_source(self.package, fact);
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
    // A domain profile must retain its admission rules even when a caller
    // uses the generic frozen entry point or verifies staged streams.
    if package.input.profile_version == super::sec_edgar::PROFILE_VERSION {
        return super::sec_edgar::interpret(
            filings,
            profile,
            None,
            Some(manifest),
            &BTreeMap::new(),
        );
    }
    if package.input.profile_version == super::gleif::PROFILE_VERSION {
        return super::gleif::interpret(filings, profile, None, Some(manifest), &BTreeMap::new());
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
