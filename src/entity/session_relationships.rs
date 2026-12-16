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
        evidence_ir::{EvidenceRecord, EvidenceTarget},
        publication::EntityPublicationSnapshot,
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
        DirectedRelationFact, RelationEntityTypeRef, RelationKindRef, TimeInterval,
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
    pub(crate) paths: Vec<RelationshipWitness>,
    by_observation: BTreeMap<String, Vec<usize>>,
    by_subject: BTreeMap<CanonicalEndpoint, Vec<usize>>,
    pub(crate) postings: BTreeMap<PostingKey, Posting>,
    witness_ids: BTreeSet<String>,
    max_posting_size: usize,
    max_paths: usize,
    subjects_by_observation: BTreeMap<String, CanonicalEndpoint>,
    restricted_observations: BTreeSet<String>,
    contradicted_observations: BTreeSet<String>,
    observations_generation: String,
    evidence_generation: Option<String>,
}

pub(crate) enum Posting {
    Retained(Vec<usize>),
    Suppressed { count: usize },
}

impl RelationshipIndex {
    fn new(profile: &Profile, solve: &SessionSolveArtifact) -> Self {
        Self {
            paths: Vec::new(),
            by_observation: BTreeMap::new(),
            by_subject: BTreeMap::new(),
            postings: BTreeMap::new(),
            witness_ids: BTreeSet::new(),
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
        }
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

fn load_registries(manifest: &SessionManifest) -> Result<BTreeMap<String, RegistryView>, Refusal> {
    manifest
        .registries
        .iter()
        .map(|binding| {
            let path = std::path::PathBuf::from(&binding.path);
            // Take the same fingerprint the solve pins. Read it again after all
            // relation witnesses have been built so a changed registry cannot be shown.
            let definition =
                fs::read(path.join("registry.json")).map_err(|error| refusal(error.to_string()))?;
            let definition_hash = hash_bytes(&definition);
            let version_metadata: Value =
                serde_json::from_slice(&definition).map_err(|error| refusal(error.to_string()))?;
            let version = version_metadata["version"]
                .as_str()
                .ok_or_else(|| refusal("Registry metadata has no version"))?;
            let snapshot_hash = registry_snapshot_hash(&path, &binding.id, version)?;
            let escrow_snapshot_hash = registry_escrow_snapshot_hash(&path)?;
            let (meta, entries) =
                registry::read_lookup_entries(&path).map_err(|error| refusal(error.to_string()))?;
            if meta.id != binding.id || meta.version != version {
                return Err(refusal("Registry changed during relationship inspection"));
            }
            let superseded = registry::read_successions(&path).into_keys().collect();
            let mut by_key = BTreeMap::<String, Vec<SnapshotEntry>>::new();
            let mut canonical_ids = BTreeSet::new();
            for entry in entries {
                canonical_ids.insert(entry.canonical_id.clone());
                by_key.entry(entry.input.clone()).or_default().push(entry);
            }
            let metadata = SessionSolveRegistry {
                id: meta.id,
                version: meta.version,
                snapshot_hash,
                escrow_snapshot_hash,
            };
            Ok((
                binding.kind.clone(),
                RegistryView {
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

fn restricted(row: &Value) -> bool {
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
            |(kind, registry)| registry.canonical(kind, id),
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
    for (direction, from, neighbor) in [
        (Direction::Outgoing, &subject, &object),
        (Direction::Incoming, &object, &subject),
    ] {
        if let Some(subject) = &from.canonical {
            index.insert(RelationshipWitness {
                witness_id: format!("{}:{:?}:{}", owner.metadata.id, direction, fact.relation_id),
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
    rows: &BTreeMap<String, Value>,
    profile: &Profile,
    registries: &BTreeMap<String, RegistryView>,
    contradicted: &BTreeSet<&str>,
    index: &mut RelationshipIndex,
) -> Result<BTreeSet<String>, Refusal> {
    let mut recovered = BTreeSet::new();
    for record in evidence
        .iter()
        .filter(|record| record.operator.operator_id == "related")
    {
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
    Ok(load_relationship_index(profile_path, snapshot, manifest, solve, evidence)?.inspect(seed))
}

pub(crate) fn load_relationship_index(
    profile_path: &Path,
    snapshot: &EntityPublicationSnapshot,
    manifest: &SessionManifest,
    solve: &SessionSolveArtifact,
    evidence: &[EvidenceRecord],
) -> Result<RelationshipIndex, Refusal> {
    let bytes = fs::read(profile_path)
        .map_err(|error| refusal(format!("Unable to read relationship profile: {error}")))?;
    let profile: Profile = serde_yaml::from_slice(&bytes)
        .map_err(|error| refusal(format!("Invalid relationship profile: {error}")))?;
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
                for fact in crate::session::parse_relation_lines(&bytes, &path)? {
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
    Ok(index)
}
