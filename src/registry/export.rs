use super::{
    MappingFile, load_registry_definition,
    package::{REGISTRY_PACKAGE_SCHEMA_VERSION, compile_registry_package},
};
use crate::{Refusal, RefusalCode, RegistryMeta};
use chrono::{DateTime, SecondsFormat, Utc};
use parquet::{
    basic::Compression,
    data_type::{ByteArray, ByteArrayType},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::Arc,
};

const EXPORT_VERSION: &str = "canon_registry_export.v0";
const SEARCH_INDEX_ARTIFACT_VERSION: &str = "canon_registry_search_index.v0";
const SEARCH_INDEX_SCHEMA_VERSION: &str = "canon_registry_search_index_schema.v1";
const NORMALIZATION_SPEC_ID: &str = "canon_registry_search_key.v0";
const PARQUET_EXPORT_ROW_GROUP_ROWS: usize = 8_192;
const DBT_SEED_COLUMNS: [&str; 18] = [
    "namespace",
    "source_input",
    "normalized_key",
    "canonical_id",
    "canonical_iri",
    "canonical_type",
    "alias_kind",
    "rule_id",
    "match_source",
    "registry_id",
    "registry_version",
    "registry_content_hash",
    "registry_package_id",
    "registry_package_version",
    "registry_package_digest",
    "registry_package_schema_version",
    "source_file",
    "entry_order",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryExportFormat {
    DbtSeed,
    DbtSeedParquet,
    SearchIndex,
    KeyCrosswalk,
    KeyCrosswalkParquet,
    RelationsSeed,
    RelationsSeedParquet,
}

impl RegistryExportFormat {
    fn as_str(self) -> &'static str {
        match self {
            Self::DbtSeed | Self::DbtSeedParquet => "dbt-seed",
            Self::SearchIndex => "search-index",
            Self::KeyCrosswalk | Self::KeyCrosswalkParquet => "key-crosswalk",
            Self::RelationsSeed | Self::RelationsSeedParquet => "relations-seed",
        }
    }

    fn is_parquet(self) -> bool {
        matches!(
            self,
            Self::DbtSeedParquet | Self::KeyCrosswalkParquet | Self::RelationsSeedParquet
        )
    }
}

#[derive(Debug, Clone)]
pub struct RegistryExportRequest {
    pub registry: PathBuf,
    pub format: RegistryExportFormat,
    pub out: PathBuf,
    pub namespace: Option<String>,
    pub source_files: Vec<String>,
    pub canonical_types: Vec<String>,
    pub rule_id_prefixes: Vec<String>,
    pub canonical_iri_prefix: String,
    pub schema_out: Option<PathBuf>,
    pub anti_collapse_test_out: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RegistryEntityCardRequest {
    pub registry: PathBuf,
    pub out: PathBuf,
    pub ids: Vec<String>,
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RegistryEntityCard {
    pub version: String,
    pub id: String,
    pub agent_id: String,
    pub kind: String,
    pub registry: RegistryEntityCardRegistry,
    pub status: String,
    pub successor: Option<String>,
    pub name: String,
    pub names: Vec<String>,
    pub keys: BTreeMap<String, Vec<String>>,
    pub part_of: Vec<RegistryEntityCardCounterpart>,
    pub units: Vec<RegistryEntityCardCounterpart>,
    pub distinct: Vec<RegistryEntityCardCounterpart>,
    pub evidence: Option<RegistryEntityCardEvidence>,
    pub truncated: Vec<RegistryEntityCardTruncation>,
    #[serde(skip)]
    authoritative_key_namespaces: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RegistryEntityCardRegistry {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct RegistryEntityCardCounterpart {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RegistryEntityCardEvidence {
    #[serde(rename = "ref")]
    pub outcome_ref: String,
    pub closure_hash: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RegistryEntityCardTruncation {
    pub field: String,
    pub kept: usize,
    pub of: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegistryExportFilters {
    pub namespace: Option<String>,
    pub source_files: Vec<String>,
    pub canonical_types: Vec<String>,
    pub rule_id_prefixes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RegistryExportSummary {
    pub source_entry_count: usize,
    pub filtered_entry_count: usize,
    pub exported_alias_count: usize,
    pub exported_entity_count: usize,
    pub skipped_filter_count: usize,
    pub skipped_shadowed_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RegistryExportOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relations: Option<Value>,
    pub version: String,
    pub format: String,
    pub registry: RegistryMeta,
    pub output_path: String,
    pub content_hash: String,
    pub normalization_spec: String,
    pub filters: RegistryExportFilters,
    pub summary: RegistryExportSummary,
    pub files: Vec<String>,
}

impl RegistryExportOutput {
    pub fn render_summary(&self) -> String {
        if let Some(stats) = &self.relations {
            return format!(
                "{} relations-seed export: {} facts, {} unbound endpoints -> {} ({})",
                self.registry.id,
                stats["facts"],
                stats["unbound_endpoints"],
                self.output_path,
                self.content_hash
            );
        }
        format!(
            "{} {} export: {} aliases, {} entities -> {} ({})",
            self.registry.id,
            self.format,
            self.summary.exported_alias_count,
            self.summary.exported_entity_count,
            self.output_path,
            self.content_hash
        )
    }

    pub fn temporal_projection_contract_json(
        &self,
        compiled_snapshot_digest: &str,
        valid_at: &str,
        known_as_of: &str,
        scope_ref: Option<&str>,
    ) -> Result<serde_json::Value, Refusal> {
        let compiled_snapshot_digest =
            normalized_blake3_digest(compiled_snapshot_digest, "compiled_snapshot_digest")?;
        let temporal = normalize_export_temporal_scope(valid_at, known_as_of)?;
        let scope_ref = scope_ref
            .map(|scope| normalized_non_empty(scope, "scope_ref"))
            .transpose()?;
        let current_format_preserves_relationship_validity =
            matches!(self.format.as_str(), "dbt-seed" | "search-index");

        Ok(json!({
            "version": "canon.registry.temporal_projection_contract.v1",
            "registry": {
                "id": self.registry.id,
                "version": self.registry.version,
            },
            "format": self.format,
            "content_hash": self.content_hash,
            "compiled_snapshot_digest": compiled_snapshot_digest,
            "valid_at": temporal.valid_at,
            "known_as_of": temporal.known_as_of,
            "mode": temporal.mode,
            "calendar": "gregorian",
            "timezone": "UTC",
            "precision": temporal.precision,
            "date_only_values_are_fabricated": false,
            "scope_ref": scope_ref,
            "current_format": {
                "preserves_compiled_snapshot_identity": true,
                "preserves_relationship_validity": current_format_preserves_relationship_validity,
                "relationship_validity_contract": if current_format_preserves_relationship_validity {
                    "projection rows identify the compiled snapshot and relationship sidecars retain valid-time/known-time intervals"
                } else {
                    "format is represented as a planned projection contract only"
                },
            },
            "portable_projection_formats": [
                {
                    "format": "dbt-seed",
                    "compiled_snapshot_fields": ["compiled_snapshot_digest", "valid_at", "known_as_of", "scope_ref"],
                    "relationship_validity": "sidecar_reference"
                },
                {
                    "format": "search-index",
                    "compiled_snapshot_fields": ["metadata.compiled_snapshot_digest", "metadata.valid_at", "metadata.known_as_of", "metadata.scope_ref"],
                    "relationship_validity": "metadata_and_relation_sidecar_reference"
                },
                {
                    "format": "parquet",
                    "compiled_snapshot_fields": ["compiled_snapshot_digest", "valid_at", "known_as_of", "scope_ref"],
                    "relationship_validity": "typed_interval_columns"
                },
                {
                    "format": "rdf",
                    "compiled_snapshot_fields": ["canon:compiledSnapshotDigest", "canon:validAt", "canon:knownAsOf", "canon:scopeRef"],
                    "relationship_validity": "valid_time_named_graph_or_reified_interval"
                }
            ]
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ExportTemporalScope {
    mode: &'static str,
    valid_at: String,
    known_as_of: String,
    precision: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct ExportRow {
    namespace: Option<String>,
    input: String,
    normalized_key: String,
    canonical_id: String,
    canonical_iri: String,
    canonical_type: String,
    alias_kind: String,
    rule_id: String,
    match_source: String,
    registry_id: String,
    registry_version: String,
    source_file: String,
    entry_order: usize,
}

#[derive(Debug, Clone, Serialize)]
struct EntityRow {
    canonical_id: String,
    canonical_iri: String,
    canonical_type: String,
    display_name: String,
    normalized_display_key: String,
    alias_count: usize,
    #[serde(skip_serializing)]
    display_rank: u8,
}

#[derive(Debug, Clone)]
struct RegistryExportSnapshot {
    registry: RegistryMeta,
    package: RegistryExportPackage,
    filters: RegistryExportFilters,
    source_entry_count: usize,
    filtered_entry_count: usize,
    skipped_filter_count: usize,
    skipped_shadowed_count: usize,
    rows: Vec<ExportRow>,
    entities: Vec<EntityRow>,
    snapshot_hash: String,
}

#[derive(Debug, Clone, Serialize)]
struct RegistryExportPackage {
    schema_version: String,
    id: String,
    version: String,
    content_digest: String,
    entry_count: usize,
    effective_mapping_count: usize,
}

impl RegistryExportSnapshot {
    fn summary(&self) -> RegistryExportSummary {
        RegistryExportSummary {
            source_entry_count: self.source_entry_count,
            filtered_entry_count: self.filtered_entry_count,
            exported_alias_count: self.rows.len(),
            exported_entity_count: self.entities.len(),
            skipped_filter_count: self.skipped_filter_count,
            skipped_shadowed_count: self.skipped_shadowed_count,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegistryExportPlannedFileRole {
    PrimaryArtifact,
    DbtSchema,
    DbtAntiCollapseTest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RegistryExportPlannedFile {
    path: PathBuf,
    role: RegistryExportPlannedFileRole,
}

#[derive(Debug, Clone)]
struct RegistryExportExecutionPlan {
    relations: Option<RelationTable>,
    request: RegistryExportRequest,
    snapshot: RegistryExportSnapshot,
    files: Vec<RegistryExportPlannedFile>,
    content_hash: String,
}

#[derive(Clone, Copy)]
struct RegistryExportBackendContract {
    id: &'static str,
    plan_files: fn(&RegistryExportRequest) -> Vec<RegistryExportPlannedFile>,
    execute: fn(&RegistryExportExecutionPlan) -> Result<(), Refusal>,
}

impl RegistryExportFormat {
    fn backend_contract(self) -> RegistryExportBackendContract {
        match self {
            Self::DbtSeed => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_dbt_seed_files,
                execute: execute_dbt_seed_backend,
            },
            Self::DbtSeedParquet => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_dbt_seed_files,
                execute: execute_dbt_seed_backend,
            },
            Self::SearchIndex => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_search_index_files,
                execute: execute_search_index_backend,
            },
            Self::KeyCrosswalk => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_search_index_files,
                execute: execute_key_crosswalk_backend,
            },
            Self::KeyCrosswalkParquet => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_search_index_files,
                execute: execute_key_crosswalk_backend,
            },
            Self::RelationsSeed | Self::RelationsSeedParquet => RegistryExportBackendContract {
                id: self.as_str(),
                plan_files: plan_dbt_seed_files,
                execute: execute_relations_seed_backend,
            },
        }
    }
}

pub fn export_registry(request: RegistryExportRequest) -> Result<RegistryExportOutput, Refusal> {
    let plan = plan_registry_export(request)?;
    execute_registry_export_plan(&plan)
}

pub fn build_entity_card_views(
    registry_path: &Path,
    ids: Option<&[String]>,
) -> Result<Vec<RegistryEntityCard>, Refusal> {
    let (_, registry, mapping_files) =
        load_registry_definition(registry_path).map_err(|error| {
            Refusal::bad_registry(&registry_path.display().to_string(), &error.to_string())
        })?;
    let source = read_card_source(registry_path, &mapping_files)?;
    let mut entities = BTreeMap::<String, CardEntity>::new();
    let mut retired = BTreeMap::<String, (String, String)>::new();
    let mut aliases = BTreeMap::<String, BTreeSet<String>>::new();

    for entry in source {
        aliases
            .entry(entry.input.clone())
            .or_default()
            .insert(entry.canonical_id.clone());
        if entry.rule_id == "SUPERSEDED_ID_ALIAS" {
            retired.insert(entry.input, (entry.canonical_id, entry.canonical_type));
            continue;
        }

        let entity = entities
            .entry(entry.canonical_id.clone())
            .or_insert_with(|| CardEntity::new(&entry.canonical_id, &entry.canonical_type));
        let key_namespace = card_key_namespace_of(&entry.rule_id);
        if let Some((namespace, authoritative)) = key_namespace {
            entity
                .keys
                .entry(namespace)
                .or_default()
                .insert(entry.input);
            if authoritative && let Some(namespace) = key_namespace_of(&entry.rule_id) {
                entity.authoritative_key_namespaces.insert(namespace);
            }
        } else if entry.rule_id == "SESSION_AGENT_ID" {
            entity.agent_id = Some(match entity.agent_id.take() {
                Some(current) => current.min(entry.input),
                None => entry.input,
            });
        } else {
            let rank = alias_display_rank(&infer_alias_kind(
                &entry.input,
                &entry.canonical_id,
                &entry.canonical_type,
                &entry.rule_id,
            ));
            if rank < 5 {
                entity.names.insert(entry.input.clone());
            }
            let candidate = (rank, entry.input);
            if entity
                .display_name
                .as_ref()
                .is_none_or(|current| candidate < *current)
            {
                entity.display_name = Some(candidate);
            }
        }
        if let Some(authority) = entry.session_authority
            && let (Some(outcome_ref), Some(closure_hash)) = (
                authority.get("outcome_ref").and_then(Value::as_str),
                authority.get("closure_hash").and_then(Value::as_str),
            )
        {
            entity
                .evidence
                .insert((outcome_ref.to_string(), closure_hash.to_string()));
        }
    }

    let mut cards = BTreeMap::<String, RegistryEntityCard>::new();
    for entity in entities.values() {
        cards.insert(entity.id.clone(), entity.to_card(&registry));
    }
    for (retired_id, (successor, kind)) in &retired {
        let Some(successor_card) = cards.get(successor) else {
            continue;
        };
        let mut card = successor_card.clone();
        card.id = retired_id.clone();
        card.kind = kind.clone();
        card.status = "retired".to_string();
        card.successor = Some(successor.clone());
        cards.insert(retired_id.clone(), card);
        aliases
            .entry(retired_id.clone())
            .or_default()
            .insert(successor.clone());
    }

    let mut part_of = BTreeMap::<String, BTreeSet<RegistryEntityCardCounterpart>>::new();
    let mut units = BTreeMap::<String, BTreeSet<RegistryEntityCardCounterpart>>::new();
    let mut distinct = BTreeMap::<String, BTreeSet<RegistryEntityCardCounterpart>>::new();
    for fact in read_jsonl_sidecar(&registry_path.join("relations.jsonl"))? {
        let relation = fact
            .get("relation")
            .and_then(|value| value.get("value"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let subject = fact
            .get("subject")
            .and_then(|value| value.get("identity_id"))
            .and_then(Value::as_str);
        let object = fact
            .get("object")
            .and_then(|value| value.get("identity_id"))
            .and_then(Value::as_str);
        let (Some(subject), Some(object)) = (subject, object) else {
            continue;
        };
        // A relation between two grains is stored by one of the two registries,
        // so either end may be the one this registry holds. The other end is
        // shown by its committed identity id.
        let local_subject = resolve_card_endpoint(subject, &aliases, &cards);
        let local_object = resolve_card_endpoint(object, &aliases, &cards);
        if local_subject.is_none() && local_object.is_none() {
            continue;
        }
        let subject_id = local_subject.unwrap_or_else(|| subject.to_string());
        let object_id = local_object.unwrap_or_else(|| object.to_string());
        if subject_id == object_id {
            continue;
        }
        match relation {
            "part_of" => {
                insert_counterpart(&mut part_of, &subject_id, &object_id, &cards);
                insert_counterpart(&mut units, &object_id, &subject_id, &cards);
            }
            "parent_of" => {
                insert_counterpart(&mut units, &subject_id, &object_id, &cards);
                insert_counterpart(&mut part_of, &object_id, &subject_id, &cards);
            }
            _ => {}
        }
    }
    for fact in read_jsonl_sidecar(&registry_path.join("_escrow/cannot_link.jsonl"))? {
        let left = fact.get("left_key").and_then(Value::as_str);
        let right = fact.get("right_key").and_then(Value::as_str);
        let (Some(left), Some(right)) = (left, right) else {
            continue;
        };
        let left_id = resolve_card_endpoint(left, &aliases, &cards);
        let right_id = resolve_card_endpoint(right, &aliases, &cards);
        match (left_id, right_id) {
            (Some(left_id), Some(right_id)) if left_id != right_id => {
                insert_counterpart(&mut distinct, &left_id, &right_id, &cards);
                insert_counterpart(&mut distinct, &right_id, &left_id, &cards);
            }
            (Some(id), None) => insert_unknown_counterpart(&mut distinct, &id, right),
            (None, Some(id)) => insert_unknown_counterpart(&mut distinct, &id, left),
            _ => {}
        }
    }

    for (id, card) in &mut cards {
        card.part_of = part_of.remove(id).unwrap_or_default().into_iter().collect();
        card.units = units.remove(id).unwrap_or_default().into_iter().collect();
        card.distinct = distinct
            .remove(id)
            .unwrap_or_default()
            .into_iter()
            .collect();
    }

    let selected = ids.map(sorted_unique_ref);
    let selected_ids = if let Some(ids) = selected {
        for id in &ids {
            if !cards.contains_key(id) {
                return Err(parse_refusal(
                    "Entity card export was asked for an unknown canonical id",
                    json!({ "id": id, "registry": registry.id }),
                    "Copy an id from the registry, then rerun canon registry export --format entity-card",
                ));
            }
        }
        ids
    } else {
        cards.keys().cloned().collect()
    };
    Ok(selected_ids
        .into_iter()
        .filter_map(|id| cards.remove(&id))
        .collect())
}

pub fn export_entity_cards(
    request: RegistryEntityCardRequest,
) -> Result<RegistryExportOutput, Refusal> {
    let (_, registry, mapping_files) =
        load_registry_definition(&request.registry).map_err(|error| {
            Refusal::bad_registry(&request.registry.display().to_string(), &error.to_string())
        })?;
    let mut cards = build_entity_card_views(
        &request.registry,
        (!request.ids.is_empty()).then_some(request.ids.as_slice()),
    )?;
    let mut rendered = Vec::with_capacity(cards.len());
    for card in &mut cards {
        apply_card_budget(card, request.max_bytes)?;
        validate_card_filename(&card.id)?;
        let path = request.out.join(format!("{}.json", card.id));
        let bytes = serde_json::to_vec(card).map_err(|error| {
            parse_refusal(
                "Failed to serialize entity card",
                json!({ "id": card.id, "error": error.to_string() }),
                "Repair the registry card inputs, then rerun the export",
            )
        })?;
        rendered.push((path, bytes));
    }
    for (path, bytes) in rendered {
        ensure_parent_dir(&path)?;
        fs::write(&path, bytes).map_err(|error| io_refusal(&path, error))?;
    }
    let card_values = cards
        .iter()
        .map(|card| serde_json::to_value(card).unwrap_or_else(|_| json!({})))
        .collect::<Vec<_>>();
    let content_hash = hash_json_value(&json!({
        "format": "entity-card",
        "registry": registry_hash_identity(&registry),
        "cards": card_values,
    }))?;
    let exported_alias_count = cards
        .iter()
        .map(|card| 1 + card.names.len() + card.keys.values().map(Vec::len).sum::<usize>())
        .sum();
    let files = cards
        .iter()
        .map(|card| {
            request
                .out
                .join(format!("{}.json", card.id))
                .display()
                .to_string()
        })
        .collect::<Vec<_>>();
    Ok(RegistryExportOutput {
        relations: None,
        version: EXPORT_VERSION.to_string(),
        format: "entity-card".to_string(),
        registry,
        output_path: request.out.display().to_string(),
        content_hash,
        normalization_spec: NORMALIZATION_SPEC_ID.to_string(),
        filters: RegistryExportFilters {
            namespace: None,
            source_files: Vec::new(),
            canonical_types: Vec::new(),
            rule_id_prefixes: Vec::new(),
        },
        summary: RegistryExportSummary {
            source_entry_count: mapping_files.iter().map(|file| file.entries.len()).sum(),
            filtered_entry_count: mapping_files.iter().map(|file| file.entries.len()).sum(),
            exported_alias_count,
            exported_entity_count: cards.len(),
            skipped_filter_count: 0,
            skipped_shadowed_count: 0,
        },
        files,
    })
}

/// Write the registry's lookup index as one JSON document
/// (`canon.registry_lookup_snapshot.v1`), for `portable::lookup_snapshot_json`.
/// Entries are in index order, which is the order lookup tries them in.
pub fn export_lookup_snapshot(
    registry_dir: &Path,
    out: &Path,
) -> Result<RegistryExportOutput, Refusal> {
    use crate::portable::snapshot::{
        RegistrySnapshot, SNAPSHOT_VERSION, SnapshotEntry, SnapshotRegistry,
    };
    let bad = |error: &dyn std::fmt::Display| {
        Refusal::bad_registry(&registry_dir.display().to_string(), &error.to_string())
    };
    let registry = super::load_registry(registry_dir).map_err(|error| bad(&error))?;
    let scope_required =
        crate::lookup::registry_has_scoped_entries(&registry).map_err(|error| bad(&error))?;
    let conn = Connection::open_with_flags(
        &registry.db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| bad(&error))?;
    let mut statement = conn
        .prepare(
            "SELECT input, canonical_id, canonical_type, rule_id, namespace, scope
             FROM entries
             ORDER BY source_file ASC, entry_order ASC",
        )
        .map_err(|error| bad(&error))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(|error| bad(&error))?;
    let mut entries = Vec::new();
    for row in rows {
        let (input, canonical_id, canonical_type, rule_id, namespace, scope) =
            row.map_err(|error| bad(&error))?;
        fn parse<T: serde::de::DeserializeOwned>(
            input: &str,
            field: &str,
            text: Option<String>,
        ) -> Result<Option<T>, Refusal> {
            text.map(|text| serde_json::from_str(&text))
                .transpose()
                .map_err(|error| {
                    parse_refusal(
                        "Registry index entry has an invalid scope or namespace",
                        json!({"input": input, "field": field, "error": error.to_string()}),
                        "Rebuild the registry index, then rerun the export",
                    )
                })
        }
        let namespace = parse(&input, "namespace", namespace)?;
        let scope = parse(&input, "scope", scope)?;
        entries.push(SnapshotEntry {
            input,
            canonical_id,
            canonical_type,
            rule_id,
            namespace,
            scope,
        });
    }
    let successions = registry
        .successions
        .keys()
        .filter_map(|id| {
            let succession = super::succession_of(&registry.successions, id)?;
            Some((id.clone(), serde_json::to_value(succession).ok()?))
        })
        .collect::<BTreeMap<_, _>>();
    let entity_count = entries
        .iter()
        .map(|entry| entry.canonical_id.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let entry_count = entries.len();
    let snapshot = RegistrySnapshot {
        version: SNAPSHOT_VERSION.to_string(),
        registry: SnapshotRegistry {
            id: registry.meta.id.clone(),
            version: registry.meta.version.clone(),
        },
        scope_required,
        entries,
        successions,
    };
    let value = serde_json::to_value(&snapshot).map_err(|error| {
        parse_refusal(
            "Failed to serialize the lookup snapshot",
            json!({"error": error.to_string()}),
            "Repair the registry, then rerun the export",
        )
    })?;
    let content_hash = hash_json_value(&value)?;
    ensure_parent_dir(out)?;
    fs::write(out, value.to_string()).map_err(|error| io_refusal(out, error))?;
    Ok(RegistryExportOutput {
        relations: None,
        version: EXPORT_VERSION.to_string(),
        format: "lookup-snapshot".to_string(),
        registry: registry.meta,
        output_path: out.display().to_string(),
        content_hash,
        normalization_spec: NORMALIZATION_SPEC_ID.to_string(),
        filters: RegistryExportFilters {
            namespace: None,
            source_files: Vec::new(),
            canonical_types: Vec::new(),
            rule_id_prefixes: Vec::new(),
        },
        summary: RegistryExportSummary {
            source_entry_count: entry_count,
            filtered_entry_count: entry_count,
            exported_alias_count: entry_count,
            exported_entity_count: entity_count,
            skipped_filter_count: 0,
            skipped_shadowed_count: 0,
        },
        files: vec![out.display().to_string()],
    })
}

#[derive(Debug, Clone)]
struct CardSourceEntry {
    input: String,
    canonical_id: String,
    canonical_type: String,
    rule_id: String,
    session_authority: Option<Value>,
}

#[derive(Debug, Clone)]
struct CardEntity {
    id: String,
    kind: String,
    agent_id: Option<String>,
    display_name: Option<(u8, String)>,
    names: BTreeSet<String>,
    keys: BTreeMap<String, BTreeSet<String>>,
    authoritative_key_namespaces: BTreeSet<String>,
    evidence: BTreeSet<(String, String)>,
}

impl CardEntity {
    fn new(id: &str, kind: &str) -> Self {
        Self {
            id: id.to_string(),
            kind: kind.to_string(),
            agent_id: None,
            display_name: None,
            names: BTreeSet::new(),
            keys: BTreeMap::new(),
            authoritative_key_namespaces: BTreeSet::new(),
            evidence: BTreeSet::new(),
        }
    }

    fn to_card(&self, registry: &RegistryMeta) -> RegistryEntityCard {
        let name = self
            .display_name
            .as_ref()
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| self.id.clone());
        RegistryEntityCard {
            version: "canon.entity_card.v0".to_string(),
            id: self.id.clone(),
            agent_id: self.agent_id.clone().unwrap_or_else(|| self.id.clone()),
            kind: self.kind.clone(),
            registry: RegistryEntityCardRegistry {
                id: registry.id.clone(),
                version: registry.version.clone(),
            },
            status: "current".to_string(),
            successor: None,
            name,
            names: self.names.iter().cloned().collect(),
            keys: self
                .keys
                .iter()
                .map(|(namespace, values)| (namespace.clone(), values.iter().cloned().collect()))
                .collect(),
            part_of: Vec::new(),
            units: Vec::new(),
            distinct: Vec::new(),
            evidence: self.evidence.iter().next().map(|(outcome_ref, hash)| {
                RegistryEntityCardEvidence {
                    outcome_ref: outcome_ref.clone(),
                    closure_hash: hash.clone(),
                }
            }),
            truncated: Vec::new(),
            authoritative_key_namespaces: self.authoritative_key_namespaces.clone(),
        }
    }
}

fn read_card_source(
    registry_path: &Path,
    mapping_files: &[MappingFile],
) -> Result<Vec<CardSourceEntry>, Refusal> {
    let mut source = Vec::new();
    for mapping_file in mapping_files {
        let text = fs::read_to_string(&mapping_file.path)
            .map_err(|error| io_refusal(&mapping_file.path, error))?;
        let raw_entries: Vec<Value> = serde_json::from_str(&text).map_err(|error| {
            Refusal::bad_registry(
                &registry_path.display().to_string(),
                &format!(
                    "Failed to parse mapping file '{}': {error}",
                    mapping_file.path.display()
                ),
            )
        })?;
        if raw_entries.len() != mapping_file.entries.len() {
            return Err(Refusal::bad_registry(
                &registry_path.display().to_string(),
                &format!(
                    "Mapping file '{}' changed while it was being read",
                    mapping_file.path.display()
                ),
            ));
        }
        for (entry, raw) in mapping_file.entries.iter().zip(raw_entries) {
            source.push(CardSourceEntry {
                input: entry.input.clone(),
                canonical_id: entry.canonical_id.clone(),
                canonical_type: entry.canonical_type.clone(),
                rule_id: entry.rule_id.clone(),
                session_authority: raw.get("session_authority").cloned(),
            });
        }
    }
    Ok(source)
}

fn read_jsonl_sidecar(path: &Path) -> Result<Vec<Value>, Refusal> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = fs::read_to_string(path).map_err(|error| io_refusal(path, error))?;
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(line_number, line)| {
            serde_json::from_str(line).map_err(|error| {
                Refusal::bad_registry(
                    &path.display().to_string(),
                    &format!("Invalid JSONL at line {}: {error}", line_number + 1),
                )
            })
        })
        .collect()
}

fn resolve_card_endpoint(
    raw: &str,
    aliases: &BTreeMap<String, BTreeSet<String>>,
    cards: &BTreeMap<String, RegistryEntityCard>,
) -> Option<String> {
    let candidate = raw
        .strip_prefix("registry:alias:")
        .or_else(|| raw.strip_prefix("registry:key:"))
        .unwrap_or(raw);
    if cards.contains_key(candidate) {
        return Some(candidate.to_string());
    }
    aliases
        .get(candidate)
        .filter(|ids| ids.len() == 1)
        .and_then(|ids| ids.iter().next().cloned())
}

fn insert_counterpart(
    values: &mut BTreeMap<String, BTreeSet<RegistryEntityCardCounterpart>>,
    owner: &str,
    counterpart: &str,
    cards: &BTreeMap<String, RegistryEntityCard>,
) {
    let card = cards.get(counterpart);
    values
        .entry(owner.to_string())
        .or_default()
        .insert(RegistryEntityCardCounterpart {
            id: Some(card.map_or_else(|| counterpart.to_string(), |card| card.id.clone())),
            name: card.map_or_else(|| counterpart.to_string(), |card| card.name.clone()),
        });
}

fn insert_unknown_counterpart(
    values: &mut BTreeMap<String, BTreeSet<RegistryEntityCardCounterpart>>,
    owner: &str,
    name: &str,
) {
    values
        .entry(owner.to_string())
        .or_default()
        .insert(RegistryEntityCardCounterpart {
            id: None,
            name: name
                .strip_prefix("registry:alias:")
                .or_else(|| name.strip_prefix("registry:key:"))
                .unwrap_or(name)
                .to_string(),
        });
}

fn sorted_unique_ref(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn card_key_namespace_of(rule_id: &str) -> Option<(String, bool)> {
    if let Some(namespace) = key_namespace_of(rule_id) {
        return Some((namespace, true));
    }
    let rule = rule_id.to_ascii_lowercase();
    let namespace = rule
        .strip_suffix("_key")
        .or_else(|| rule.strip_suffix("_keys"))
        .filter(|namespace| !namespace.is_empty())?;
    Some((namespace.to_string(), false))
}

fn apply_card_budget(
    card: &mut RegistryEntityCard,
    max_bytes: Option<usize>,
) -> Result<(), Refusal> {
    let Some(max_bytes) = max_bytes else {
        return Ok(());
    };
    if card_size(card)? <= max_bytes {
        return Ok(());
    }

    if card.distinct.len() > 5 {
        let of = card.distinct.len();
        card.distinct.truncate(5);
        card.truncated.push(RegistryEntityCardTruncation {
            field: "distinct".to_string(),
            kept: 5,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    if card.names.len() > 5 {
        let of = card.names.len();
        card.names.truncate(5);
        card.truncated.push(RegistryEntityCardTruncation {
            field: "names".to_string(),
            kept: 5,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    if card.units.len() > 5 {
        let of = card.units.len();
        card.units.truncate(5);
        card.truncated.push(RegistryEntityCardTruncation {
            field: "units".to_string(),
            kept: 5,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    let removable_namespaces = card
        .keys
        .keys()
        .filter(|namespace| !card.authoritative_key_namespaces.contains(*namespace))
        .cloned()
        .collect::<Vec<_>>();
    for namespace in removable_namespaces {
        let of = card.keys.get(&namespace).map_or(0, Vec::len);
        card.keys.remove(&namespace);
        card.truncated.push(RegistryEntityCardTruncation {
            field: format!("keys.{namespace}"),
            kept: 0,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    if !card.distinct.is_empty() {
        let of = card.distinct.len();
        card.distinct.clear();
        card.truncated.push(RegistryEntityCardTruncation {
            field: "distinct".to_string(),
            kept: 0,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    if !card.units.is_empty() {
        let of = card.units.len();
        card.units.clear();
        card.truncated.push(RegistryEntityCardTruncation {
            field: "units".to_string(),
            kept: 0,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }
    if !card.names.is_empty() {
        let of = card.names.len();
        card.names.clear();
        card.truncated.push(RegistryEntityCardTruncation {
            field: "names".to_string(),
            kept: 0,
            of,
        });
        if card_size(card)? <= max_bytes {
            return Ok(());
        }
    }

    let minimum_bytes = card_size(card)?;
    Err(parse_refusal(
        &format!(
            "Entity card cannot fit the requested --max-bytes budget; minimum is {minimum_bytes} bytes"
        ),
        json!({
            "id": card.id,
            "max_bytes": max_bytes,
            "minimum_bytes": minimum_bytes,
            "writes_performed": false,
        }),
        "Increase --max-bytes to at least the reported minimum_bytes, then rerun the export",
    ))
}

fn card_size(card: &RegistryEntityCard) -> Result<usize, Refusal> {
    serde_json::to_vec(card)
        .map(|bytes| bytes.len())
        .map_err(|error| {
            parse_refusal(
                "Failed to measure entity card",
                json!({ "id": card.id, "error": error.to_string() }),
                "Repair the registry card inputs, then rerun the export",
            )
        })
}

fn validate_card_filename(id: &str) -> Result<(), Refusal> {
    let path = Path::new(id);
    if id.is_empty()
        || id == "."
        || id == ".."
        || path.components().count() != 1
        || path.file_name().and_then(|name| name.to_str()) != Some(id)
    {
        return Err(parse_refusal(
            "Entity card id is not safe as a single output filename",
            json!({ "id": id }),
            "Use a canonical id without path separators, then rerun the export",
        ));
    }
    Ok(())
}

fn plan_registry_export(
    request: RegistryExportRequest,
) -> Result<RegistryExportExecutionPlan, Refusal> {
    validate_request(&request)?;
    let relations = if request.format.as_str() == "relations-seed" {
        Some(relation_table(&request.registry)?)
    } else {
        None
    };
    let snapshot = build_export_snapshot(&request)?;
    let backend = request.format.backend_contract();

    Ok(RegistryExportExecutionPlan {
        content_hash: if let Some(table) = &relations {
            hash_json_value(&json!([
                table.pin,
                &table.rows,
                request.format.is_parquet()
            ]))?
        } else {
            hash_backend_export(request.format, &snapshot)?
        },
        relations,
        files: (backend.plan_files)(&request),
        request,
        snapshot,
    })
}

fn execute_registry_export_plan(
    plan: &RegistryExportExecutionPlan,
) -> Result<RegistryExportOutput, Refusal> {
    let backend = plan.request.format.backend_contract();
    (backend.execute)(plan)?;

    Ok(RegistryExportOutput {
        relations: plan.relations.as_ref().map(|table| json!({
            "facts":table.rows.len(), "unbound_endpoints":table.unbound, "snapshot_hash":table.pin
        })),
        version: EXPORT_VERSION.to_string(),
        format: backend.id.to_string(),
        registry: plan.snapshot.registry.clone(),
        output_path: plan.request.out.display().to_string(),
        content_hash: plan.content_hash.clone(),
        normalization_spec: NORMALIZATION_SPEC_ID.to_string(),
        filters: plan.snapshot.filters.clone(),
        summary: plan.snapshot.summary(),
        files: plan
            .files
            .iter()
            .map(|file| file.path.display().to_string())
            .collect(),
    })
}

fn validate_request(request: &RegistryExportRequest) -> Result<(), Refusal> {
    if request.canonical_iri_prefix.trim().is_empty() {
        return Err(parse_refusal(
            "Registry export requires a non-empty --canonical-iri-prefix",
            json!({ "canonical_iri_prefix": request.canonical_iri_prefix }),
            "canon registry export --canonical-iri-prefix cmdrvl:",
        ));
    }

    if matches!(
        request.format,
        RegistryExportFormat::DbtSeed | RegistryExportFormat::DbtSeedParquet
    ) && request.namespace.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(parse_refusal(
            "canon registry export --format dbt-seed requires --namespace",
            json!({ "format": request.format.as_str() }),
            "canon registry export --format dbt-seed --namespace <CONTEXT> --registry <DIR> --out <seed.csv>",
        ));
    }

    if request.format.as_str() == "relations-seed" {
        if request.namespace.is_some()
            || !request.source_files.is_empty()
            || !request.canonical_types.is_empty()
            || !request.rule_id_prefixes.is_empty()
            || request.anti_collapse_test_out.is_some()
            || request.schema_out.as_ref() == Some(&request.out)
        {
            return Err(parse_refusal(
                "relations-seed exports every fact to a distinct output",
                json!({"writes_performed":false}),
                "Use --out and optionally --schema-out and --parquet",
            ));
        }
        return Ok(());
    }
    if !matches!(
        request.format,
        RegistryExportFormat::DbtSeed | RegistryExportFormat::DbtSeedParquet
    ) && (request.schema_out.is_some() || request.anti_collapse_test_out.is_some())
    {
        return Err(parse_refusal(
            "dbt scaffold outputs are only valid with --format dbt-seed",
            json!({
                "format": request.format.as_str(),
                "schema_out": request.schema_out.as_ref().map(|path| path.display().to_string()),
                "anti_collapse_test_out": request.anti_collapse_test_out.as_ref().map(|path| path.display().to_string()),
            }),
            "Remove --schema-out/--anti-collapse-test-out or use --format dbt-seed",
        ));
    }

    Ok(())
}

fn build_export_snapshot(
    request: &RegistryExportRequest,
) -> Result<RegistryExportSnapshot, Refusal> {
    let (_, registry, mapping_files) =
        load_registry_definition(&request.registry).map_err(|error| {
            Refusal::bad_registry(&request.registry.display().to_string(), &error.to_string())
        })?;
    let package = build_export_package(request)?;

    let filters = RegistryExportFilters {
        namespace: request.namespace.clone(),
        source_files: sorted_unique(request.source_files.clone()),
        canonical_types: sorted_unique(request.canonical_types.clone()),
        rule_id_prefixes: sorted_unique(request.rule_id_prefixes.clone()),
    };
    let source_entry_count = mapping_files.iter().map(|file| file.entries.len()).sum();
    let (rows, filtered_entry_count, skipped_filter_count, skipped_shadowed_count) = collect_rows(
        &registry,
        &mapping_files,
        &filters,
        &request.canonical_iri_prefix,
    );
    let entities = collect_entities(&rows);
    let snapshot_hash = hash_snapshot(&registry, &package, &filters, &rows, &entities)?;

    Ok(RegistryExportSnapshot {
        registry,
        package,
        filters,
        source_entry_count,
        filtered_entry_count,
        skipped_filter_count,
        skipped_shadowed_count,
        rows,
        entities,
        snapshot_hash,
    })
}

fn build_export_package(request: &RegistryExportRequest) -> Result<RegistryExportPackage, Refusal> {
    let package = compile_registry_package(&request.registry).map_err(|error| {
        Refusal::bad_registry(
            &request.registry.display().to_string(),
            &format!("failed to compile registry package for export: {error}"),
        )
    })?;
    Ok(RegistryExportPackage {
        schema_version: REGISTRY_PACKAGE_SCHEMA_VERSION.to_string(),
        id: package.registry.id,
        version: package.registry.version,
        content_digest: package.content_digest,
        entry_count: package.entry_count,
        effective_mapping_count: package.effective_mapping_count,
    })
}

fn collect_rows(
    registry: &RegistryMeta,
    mapping_files: &[MappingFile],
    filters: &RegistryExportFilters,
    canonical_iri_prefix: &str,
) -> (Vec<ExportRow>, usize, usize, usize) {
    let mut rows = Vec::new();
    let mut seen_inputs = BTreeSet::new();
    let mut filtered_entry_count = 0;
    let mut skipped_filter_count = 0;
    let mut skipped_shadowed_count = 0;

    for mapping_file in mapping_files {
        let source_file = mapping_file
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown")
            .to_string();
        for (entry_order, entry) in mapping_file.entries.iter().enumerate() {
            if !passes_filters(
                entry.canonical_type.as_str(),
                entry.rule_id.as_str(),
                &source_file,
                filters,
            ) {
                skipped_filter_count += 1;
                continue;
            }
            filtered_entry_count += 1;
            let input = ascii_trim(&entry.input).to_string();
            if !seen_inputs.insert(input.clone()) {
                skipped_shadowed_count += 1;
                continue;
            }
            rows.push(ExportRow {
                namespace: filters.namespace.clone(),
                normalized_key: normalize_search_key(&input),
                canonical_iri: canonical_iri(&entry.canonical_id, canonical_iri_prefix),
                alias_kind: infer_alias_kind(
                    &input,
                    &entry.canonical_id,
                    &entry.canonical_type,
                    &entry.rule_id,
                ),
                match_source: infer_match_source(&entry.rule_id),
                input,
                canonical_id: entry.canonical_id.clone(),
                canonical_type: entry.canonical_type.clone(),
                rule_id: entry.rule_id.clone(),
                registry_id: registry.id.clone(),
                registry_version: registry.version.clone(),
                source_file: source_file.clone(),
                entry_order,
            });
        }
    }

    (
        rows,
        filtered_entry_count,
        skipped_filter_count,
        skipped_shadowed_count,
    )
}

fn passes_filters(
    canonical_type: &str,
    rule_id: &str,
    source_file: &str,
    filters: &RegistryExportFilters,
) -> bool {
    (filters.source_files.is_empty()
        || filters
            .source_files
            .iter()
            .any(|value| value == source_file))
        && (filters.canonical_types.is_empty()
            || filters
                .canonical_types
                .iter()
                .any(|value| value == canonical_type))
        && (filters.rule_id_prefixes.is_empty()
            || filters
                .rule_id_prefixes
                .iter()
                .any(|prefix| rule_id.starts_with(prefix)))
}

fn collect_entities(rows: &[ExportRow]) -> Vec<EntityRow> {
    let mut entities = BTreeMap::<(String, String), EntityRow>::new();
    for row in rows {
        let key = (row.canonical_type.clone(), row.canonical_id.clone());
        let rank = alias_display_rank(&row.alias_kind);
        let entry = entities.entry(key).or_insert_with(|| EntityRow {
            canonical_id: row.canonical_id.clone(),
            canonical_iri: row.canonical_iri.clone(),
            canonical_type: row.canonical_type.clone(),
            display_name: row.input.clone(),
            normalized_display_key: row.normalized_key.clone(),
            alias_count: 0,
            display_rank: rank,
        });
        entry.alias_count += 1;
        if rank < entry.display_rank {
            entry.display_name = row.input.clone();
            entry.normalized_display_key = row.normalized_key.clone();
            entry.display_rank = rank;
        }
    }

    entities.into_values().collect()
}

fn write_dbt_seed(path: &Path, plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    ensure_parent_dir(path)?;
    let file = File::create(path).map_err(|error| io_refusal(path, error))?;
    let mut writer = csv::Writer::from_writer(file);
    let package = &plan.snapshot.package;
    writer
        .write_record([
            "namespace",
            "source_input",
            "normalized_key",
            "canonical_id",
            "canonical_iri",
            "canonical_type",
            "alias_kind",
            "rule_id",
            "match_source",
            "registry_id",
            "registry_version",
            "registry_content_hash",
            "registry_package_id",
            "registry_package_version",
            "registry_package_digest",
            "registry_package_schema_version",
            "source_file",
            "entry_order",
        ])
        .map_err(|error| io_refusal(path, error))?;

    let content_hash = hash_rows_only(&plan.snapshot.rows)?;
    for row in &plan.snapshot.rows {
        writer
            .write_record([
                row.namespace.as_deref().unwrap_or_default(),
                &row.input,
                &row.normalized_key,
                &row.canonical_id,
                &row.canonical_iri,
                &row.canonical_type,
                &row.alias_kind,
                &row.rule_id,
                &row.match_source,
                &row.registry_id,
                &row.registry_version,
                &content_hash,
                &package.id,
                &package.version,
                &package.content_digest,
                &package.schema_version,
                &row.source_file,
                &row.entry_order.to_string(),
            ])
            .map_err(|error| io_refusal(path, error))?;
    }
    writer.flush().map_err(|error| io_refusal(path, error))?;
    Ok(())
}

fn write_dbt_seed_parquet(path: &Path, plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    let content_hash = hash_rows_only(&plan.snapshot.rows)?;
    let package = &plan.snapshot.package;
    let columns = DBT_SEED_COLUMNS
        .iter()
        .map(|column| (*column).to_string())
        .collect::<Vec<_>>();
    write_parquet_string_table(
        path,
        &columns,
        plan.snapshot.rows.len(),
        |row_index, column| {
            let row = &plan.snapshot.rows[row_index];
            match column {
                0 => row.namespace.clone().unwrap_or_default(),
                1 => row.input.clone(),
                2 => row.normalized_key.clone(),
                3 => row.canonical_id.clone(),
                4 => row.canonical_iri.clone(),
                5 => row.canonical_type.clone(),
                6 => row.alias_kind.clone(),
                7 => row.rule_id.clone(),
                8 => row.match_source.clone(),
                9 => row.registry_id.clone(),
                10 => row.registry_version.clone(),
                11 => content_hash.clone(),
                12 => package.id.clone(),
                13 => package.version.clone(),
                14 => package.content_digest.clone(),
                15 => package.schema_version.clone(),
                16 => row.source_file.clone(),
                17 => row.entry_order.to_string(),
                _ => String::new(),
            }
        },
    )
}

fn write_parquet_string_table(
    path: &Path,
    columns: &[String],
    row_count: usize,
    mut value_at: impl FnMut(usize, usize) -> String,
) -> Result<(), Refusal> {
    let mut schema = String::from("message canon_registry_export {\n");
    for column in columns {
        if !valid_parquet_identifier(column) {
            return Err(parse_refusal(
                "Registry export column cannot be represented by the Parquet schema",
                json!({"column": column, "writes_performed": false}),
                "Use a key namespace containing only ASCII letters, digits, and underscores",
            ));
        }
        schema.push_str(&format!("  REQUIRED BINARY {column} (UTF8);\n"));
    }
    schema.push_str("}\n");
    let schema = parse_message_type(&schema).map_err(|error| {
        parse_refusal(
            "Could not construct the registry export Parquet schema",
            json!({"error": error.to_string(), "writes_performed": false}),
            "Check the registry export columns, then rerun the Parquet export",
        )
    })?;

    ensure_parent_dir(path)?;
    let file = File::create(path).map_err(|error| io_refusal(path, error))?;
    let properties = Arc::new(
        WriterProperties::builder()
            .set_compression(Compression::SNAPPY)
            .set_created_by("canon registry export".to_string())
            .build(),
    );
    let mut writer = SerializedFileWriter::new(file, Arc::new(schema), properties)
        .map_err(|error| io_refusal(path, error))?;
    let mut row_start = 0;
    while row_start < row_count {
        let row_end = row_start
            .saturating_add(PARQUET_EXPORT_ROW_GROUP_ROWS)
            .min(row_count);
        let mut row_group = writer
            .next_row_group()
            .map_err(|error| io_refusal(path, error))?;
        for column_index in 0..columns.len() {
            let mut column = row_group
                .next_column()
                .map_err(|error| io_refusal(path, error))?
                .ok_or_else(|| {
                    parse_refusal(
                        "Parquet writer returned fewer columns than the declared schema",
                        json!({"column_index": column_index}),
                        "Rerun the registry export with a valid Parquet schema",
                    )
                })?;
            let values = (row_start..row_end)
                .map(|row_index| ByteArray::from(value_at(row_index, column_index).into_bytes()))
                .collect::<Vec<_>>();
            column
                .typed::<ByteArrayType>()
                .write_batch(&values, None, None)
                .map_err(|error| io_refusal(path, error))?;
            column.close().map_err(|error| io_refusal(path, error))?;
        }
        row_group.close().map_err(|error| io_refusal(path, error))?;
        row_start = row_end;
    }
    writer.close().map_err(|error| io_refusal(path, error))?;
    Ok(())
}

fn valid_parquet_identifier(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn write_dbt_schema(path: &Path, seed_path: &Path) -> Result<(), Refusal> {
    ensure_parent_dir(path)?;
    let seed_name = dbt_seed_name(seed_path);
    let body = format!(
        "version: 2\nseeds:\n  - name: {seed_name}\n    description: Canon registry export seed with immutable package provenance.\n    columns:\n      - name: namespace\n        tests:\n          - not_null\n      - name: source_input\n        tests:\n          - not_null\n      - name: normalized_key\n        tests:\n          - not_null\n      - name: canonical_id\n        tests:\n          - not_null\n      - name: canonical_iri\n        tests:\n          - not_null\n      - name: canonical_type\n        tests:\n          - not_null\n      - name: alias_kind\n        tests:\n          - not_null\n      - name: rule_id\n        tests:\n          - not_null\n      - name: match_source\n        tests:\n          - not_null\n      - name: registry_id\n        tests:\n          - not_null\n      - name: registry_version\n        tests:\n          - not_null\n      - name: registry_content_hash\n        tests:\n          - not_null\n      - name: registry_package_id\n        tests:\n          - not_null\n      - name: registry_package_version\n        tests:\n          - not_null\n      - name: registry_package_digest\n        tests:\n          - not_null\n      - name: registry_package_schema_version\n        tests:\n          - not_null\n      - name: source_file\n        tests:\n          - not_null\n      - name: entry_order\n        tests:\n          - not_null\n"
    );
    fs::write(path, body).map_err(|error| io_refusal(path, error))
}

fn write_anti_collapse_test(path: &Path, seed_path: &Path) -> Result<(), Refusal> {
    ensure_parent_dir(path)?;
    let seed_name = dbt_seed_name(seed_path);
    let body = format!(
        "select\n  namespace,\n  normalized_key,\n  count(*) as source_alias_count,\n  count(distinct canonical_id) as canonical_id_count\nfrom {{{{ ref('{seed_name}') }}}}\ngroup by 1, 2\nhaving count(distinct canonical_id) > 1\n"
    );
    fs::write(path, body).map_err(|error| io_refusal(path, error))
}

#[derive(Debug, Clone)]
struct RelationTable {
    pin: String,
    unbound: usize,
    rows: Vec<Vec<String>>,
}

const RELATION_COLUMNS: &[&str] = &[
    "relation",
    "subject_id",
    "object_id",
    "relation_id",
    "subject_registry_id",
    "object_registry_id",
    "subject_entity_type",
    "object_entity_type",
    "edge_key",
    "raw_subject_id",
    "raw_object_id",
    "subject_binding",
    "object_binding",
    "registry_id",
    "registry_version",
    "registry_content_hash",
    "direction",
    "relation_kind",
    "subject_type_ref",
    "object_type_ref",
    "policy_ref",
    "valid_time",
    "source_system",
    "locator",
    "fragment",
    "observed_at",
    "closure_hash",
    "outcome_ref",
];

fn relation_table(root: &Path) -> Result<RelationTable, Refusal> {
    use crate::temporal::relation::RelationKindRef;
    let identity = super::registry_identity(root)?;
    let bindings = super::relations::Bindings::load(root)?;
    let path = root.join("relations.jsonl");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(io_refusal(&path, err)),
    };
    let mut table = RelationTable {
        pin: identity.content_hash,
        unbound: 0,
        rows: Vec::new(),
    };
    let mut lines = bytes
        .split(|&b| b == b'\n')
        .enumerate()
        .filter(|(_, line)| !line.iter().all(u8::is_ascii_whitespace));
    for fact in crate::session::parse_relation_lines(&bytes, &path)? {
        let line = lines.next().expect("one fact per nonempty line").0 + 1;
        bindings.check(root, &fact, line)?;
        let relation = match &fact.relation {
            RelationKindRef::Core { class } => format!("{class:?}").to_ascii_lowercase(),
            RelationKindRef::Extension { value, .. } => value.clone(),
        };
        let mut status = |endpoint: &crate::temporal::relation::RelationEndpoint| {
            if bindings.is_local(endpoint) {
                "resolved".to_string()
            } else {
                table.unbound += 1;
                "unbound_registry".to_string()
            }
        };
        let subject = &fact.subject;
        let object = &fact.object;
        let source = &fact.provenance;
        table.rows.push(vec![
            relation,
            bindings.resolve(subject).expect("checked"),
            bindings.resolve(object).expect("checked"),
            fact.relation_id.clone(),
            bindings.registry_id(subject).into(),
            bindings.registry_id(object).into(),
            crate::registry_lint::relation_grain(&subject.entity_type),
            crate::registry_lint::relation_grain(&object.entity_type),
            fact.edge_key.clone(),
            subject.identity_id.clone(),
            object.identity_id.clone(),
            status(subject),
            status(object),
            identity.registry_id.clone(),
            identity.registry_version.clone(),
            table.pin.clone(),
            "subject_to_object".into(),
            json!(fact.relation).to_string(),
            json!(subject.entity_type).to_string(),
            json!(object.entity_type).to_string(),
            fact.policy_ref.clone(),
            json!(fact.valid_time).to_string(),
            source.source_system.clone(),
            source.locator.clone(),
            source.fragment.clone().unwrap_or_default(),
            source.observed_at.clone().unwrap_or_default(),
            source.closure_hash.clone().unwrap_or_default(),
            source.outcome_ref.clone().unwrap_or_default(),
        ]);
    }
    table.rows.sort();
    Ok(table)
}

fn execute_relations_seed_backend(plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    let table = plan.relations.as_ref().expect("planned relations");
    let request = &plan.request;
    if super::registry_identity(&request.registry)?.content_hash != table.pin {
        return Err(Refusal::bad_registry(
            &request.registry.display().to_string(),
            "Registry changed during relation export",
        ));
    }
    let columns = RELATION_COLUMNS
        .iter()
        .map(|col| col.to_string())
        .collect::<Vec<_>>();
    if request.format.is_parquet() {
        write_parquet_string_table(&request.out, &columns, table.rows.len(), |i, j| {
            table.rows[i][j].clone()
        })?;
    } else {
        write_csv_table(&request.out, &columns, &table.rows)?;
    }
    if let Some(path) = &request.schema_out {
        ensure_parent_dir(path)?;
        let mut body = format!(
            "version: 2\nseeds:\n  - name: {}\n    columns:\n",
            json!(dbt_seed_name(&request.out))
        );
        for col in columns {
            body.push_str(&format!("      - name: {col}\n"));
        }
        fs::write(path, body).map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn execute_dbt_seed_backend(plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    if plan.request.format.is_parquet() {
        write_dbt_seed_parquet(&plan.request.out, plan)?;
    } else {
        write_dbt_seed(&plan.request.out, plan)?;
    }
    for file in &plan.files {
        match file.role {
            RegistryExportPlannedFileRole::PrimaryArtifact => {}
            RegistryExportPlannedFileRole::DbtSchema => {
                write_dbt_schema(&file.path, &plan.request.out)?;
            }
            RegistryExportPlannedFileRole::DbtAntiCollapseTest => {
                write_anti_collapse_test(&file.path, &plan.request.out)?;
            }
        }
    }
    Ok(())
}

/// The rule-id prefix of aliases that carry an authoritative key value.
const KEY_ALIAS_RULE_PREFIX: &str = "SESSION_KEY_";
/// Separator for several values of one namespace in one crosswalk cell.
const CROSSWALK_VALUE_SEPARATOR: &str = ";";

/// The key namespace a rule id names (`SESSION_KEY_CIK` is `cik`), if any.
fn key_namespace_of(rule_id: &str) -> Option<String> {
    rule_id
        .strip_prefix(KEY_ALIAS_RULE_PREFIX)
        .filter(|namespace| !namespace.is_empty())
        .map(|namespace| namespace.to_ascii_lowercase())
}

/// One header and the rows of the key-to-key crosswalk: one row per canonical
/// ID that holds at least one key alias, one column per namespace present,
/// several values of one namespace joined in sorted order. Deterministic.
fn render_key_crosswalk(rows: &[ExportRow]) -> (Vec<String>, Vec<Vec<String>>) {
    let mut namespaces = BTreeSet::new();
    let mut keys = BTreeMap::<(String, String), BTreeMap<String, BTreeSet<String>>>::new();
    let mut name_rows = Vec::new();
    for row in rows {
        match key_namespace_of(&row.rule_id) {
            Some(namespace) => {
                namespaces.insert(namespace.clone());
                keys.entry((row.canonical_type.clone(), row.canonical_id.clone()))
                    .or_default()
                    .entry(namespace)
                    .or_default()
                    .insert(row.input.clone());
            }
            None => name_rows.push(row.clone()),
        }
    }
    let names = collect_entities(&name_rows)
        .into_iter()
        .map(|entity| {
            (
                (entity.canonical_type, entity.canonical_id),
                entity.display_name,
            )
        })
        .collect::<BTreeMap<_, _>>();

    let mut header = vec![
        "canonical_id".to_string(),
        "canonical_type".to_string(),
        "primary_name".to_string(),
    ];
    header.extend(namespaces.iter().cloned());
    let mut table = Vec::new();
    for ((canonical_type, canonical_id), by_namespace) in &keys {
        let mut record = vec![
            canonical_id.clone(),
            canonical_type.clone(),
            names
                .get(&(canonical_type.clone(), canonical_id.clone()))
                .cloned()
                .unwrap_or_default(),
        ];
        for namespace in &namespaces {
            record.push(
                by_namespace
                    .get(namespace)
                    .map(|values| {
                        values
                            .iter()
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join(CROSSWALK_VALUE_SEPARATOR)
                    })
                    .unwrap_or_default(),
            );
        }
        table.push(record);
    }
    table.sort_by(|left, right| left[0].cmp(&right[0]).then_with(|| left[1].cmp(&right[1])));
    (header, table)
}

fn write_key_crosswalk(path: &Path, plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    let (header, table) = render_key_crosswalk(&plan.snapshot.rows);
    write_csv_table(path, &header, &table)
}

fn write_csv_table(path: &Path, header: &[String], table: &[Vec<String>]) -> Result<(), Refusal> {
    ensure_parent_dir(path)?;
    let file = File::create(path).map_err(|error| io_refusal(path, error))?;
    let mut writer = csv::Writer::from_writer(file);
    writer
        .write_record(header)
        .map_err(|error| io_refusal(path, error))?;
    for record in table {
        writer
            .write_record(record)
            .map_err(|error| io_refusal(path, error))?;
    }
    writer.flush().map_err(|error| io_refusal(path, error))?;
    Ok(())
}

fn write_key_crosswalk_parquet(
    path: &Path,
    plan: &RegistryExportExecutionPlan,
) -> Result<(), Refusal> {
    let (header, table) = render_key_crosswalk(&plan.snapshot.rows);
    let row_count = table.len();
    write_parquet_string_table(path, &header, row_count, |row_index, column| {
        table[row_index][column].clone()
    })
}

fn execute_key_crosswalk_backend(plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    if plan.request.format.is_parquet() {
        write_key_crosswalk_parquet(&plan.request.out, plan)
    } else {
        write_key_crosswalk(&plan.request.out, plan)
    }
}

fn execute_search_index_backend(plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    write_search_index(&plan.request.out, plan)
}

fn plan_dbt_seed_files(request: &RegistryExportRequest) -> Vec<RegistryExportPlannedFile> {
    let mut files = vec![RegistryExportPlannedFile {
        path: request.out.clone(),
        role: RegistryExportPlannedFileRole::PrimaryArtifact,
    }];
    if let Some(path) = &request.schema_out {
        files.push(RegistryExportPlannedFile {
            path: path.clone(),
            role: RegistryExportPlannedFileRole::DbtSchema,
        });
    }
    if let Some(path) = &request.anti_collapse_test_out {
        files.push(RegistryExportPlannedFile {
            path: path.clone(),
            role: RegistryExportPlannedFileRole::DbtAntiCollapseTest,
        });
    }
    files
}

fn plan_search_index_files(request: &RegistryExportRequest) -> Vec<RegistryExportPlannedFile> {
    vec![RegistryExportPlannedFile {
        path: request.out.clone(),
        role: RegistryExportPlannedFileRole::PrimaryArtifact,
    }]
}

fn write_search_index(path: &Path, plan: &RegistryExportExecutionPlan) -> Result<(), Refusal> {
    ensure_parent_dir(path)?;
    let context_ids = plan
        .snapshot
        .entities
        .iter()
        .map(|entity| entity.canonical_id.clone())
        .collect::<Vec<_>>();
    let context_cards = build_entity_card_views(&plan.request.registry, Some(&context_ids))?;
    let mut conn = Connection::open(path).map_err(|error| io_refusal(path, error))?;
    conn.execute_batch(RESET_SEARCH_INDEX_SCHEMA)
        .map_err(|error| io_refusal(path, error))?;
    conn.execute_batch(SEARCH_INDEX_SCHEMA)
        .map_err(|error| io_refusal(path, error))?;

    let tx = conn
        .transaction()
        .map_err(|error| io_refusal(path, error))?;
    insert_search_metadata(&tx, plan, path)?;
    insert_search_capabilities(&tx, path)?;
    insert_search_scoring_spec(&tx, path)?;
    insert_entities(&tx, &plan.snapshot.entities, path)?;
    insert_aliases(&tx, &plan.snapshot.rows, path)?;
    insert_external_keys(&tx, &plan.snapshot.rows, path)?;
    insert_entity_context(&tx, &context_cards, path)?;
    tx.commit().map_err(|error| io_refusal(path, error))?;
    Ok(())
}

fn insert_search_metadata(
    conn: &Connection,
    plan: &RegistryExportExecutionPlan,
    path: &Path,
) -> Result<(), Refusal> {
    let normalization_spec = json!({
        "id": NORMALIZATION_SPEC_ID,
        "description": "ASCII uppercase, then remove every non A-Z/0-9 character",
        "steps": ["ascii_uppercase", "drop_non_ascii_alphanumeric"],
    });
    let metadata = [
        (
            "artifact_version",
            SEARCH_INDEX_ARTIFACT_VERSION.to_string(),
        ),
        ("schema_version", SEARCH_INDEX_SCHEMA_VERSION.to_string()),
        ("artifact_role", "serving_projection".to_string()),
        (
            "cache_policy",
            "standalone_export_not_internal_cache".to_string(),
        ),
        ("open_mode", "read_only_serving".to_string()),
        (
            "identity_contract",
            "exact registry snapshot; search normalization is serving-only".to_string(),
        ),
        ("registry_id", plan.snapshot.registry.id.clone()),
        ("registry_version", plan.snapshot.registry.version.clone()),
        ("registry_source", plan.snapshot.registry.source.clone()),
        (
            "registry_entry_count",
            plan.snapshot.package.entry_count.to_string(),
        ),
        (
            "registry_effective_mapping_count",
            plan.snapshot.package.effective_mapping_count.to_string(),
        ),
        (
            "registry_package_schema_version",
            plan.snapshot.package.schema_version.clone(),
        ),
        ("registry_package_id", plan.snapshot.package.id.clone()),
        (
            "registry_package_version",
            plan.snapshot.package.version.clone(),
        ),
        (
            "registry_package_digest",
            plan.snapshot.package.content_digest.clone(),
        ),
        ("format", plan.request.format.as_str().to_string()),
        ("content_hash", plan.content_hash.clone()),
        ("snapshot_hash", plan.snapshot.snapshot_hash.clone()),
        ("generated_at", "1970-01-01T00:00:00Z".to_string()),
        (
            "generation_time_policy",
            "deterministic_export_no_wall_clock".to_string(),
        ),
        (
            "source_entry_count",
            plan.snapshot.source_entry_count.to_string(),
        ),
        (
            "filtered_entry_count",
            plan.snapshot.filtered_entry_count.to_string(),
        ),
        ("exported_alias_count", plan.snapshot.rows.len().to_string()),
        (
            "exported_entity_count",
            plan.snapshot.entities.len().to_string(),
        ),
        (
            "skipped_filter_count",
            plan.snapshot.skipped_filter_count.to_string(),
        ),
        (
            "skipped_shadowed_count",
            plan.snapshot.skipped_shadowed_count.to_string(),
        ),
        ("normalization_spec_id", NORMALIZATION_SPEC_ID.to_string()),
        ("normalization_spec", normalization_spec.to_string()),
        (
            "canonical_iri_prefix",
            plan.request.canonical_iri_prefix.clone(),
        ),
        (
            "namespace",
            plan.request.namespace.clone().unwrap_or_default(),
        ),
        (
            "filters",
            serde_json::to_string(&plan.snapshot.filters).map_err(|error| {
                parse_refusal(
                    "Failed to serialize registry export filters",
                    json!({ "error": error.to_string() }),
                    "Rerun canon registry export with valid filters",
                )
            })?,
        ),
    ];
    for (key, value) in metadata {
        conn.execute(
            "INSERT INTO metadata (key, value) VALUES (?, ?)",
            params![key, value],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn insert_search_capabilities(conn: &Connection, path: &Path) -> Result<(), Refusal> {
    let capabilities = [
        (
            "exact_alias_lookup",
            true,
            "aliases.alias preserves exact registry aliases after ASCII-trim",
        ),
        (
            "normalized_key_search",
            true,
            "aliases.normalized_key is a serving key only and never changes canonical identity",
        ),
        (
            "fts_alias_search",
            true,
            "aliases_fts indexes alias, normalized_key, canonical_id, and canonical_iri",
        ),
        (
            "canonical_iri_projection",
            true,
            "aliases, entities, and external_keys carry canonical_iri",
        ),
        (
            "source_rule_provenance",
            true,
            "aliases carry source_file, entry_order, rule_id, match_source, and registry_version",
        ),
        (
            "registry_package_trace",
            true,
            "metadata pins registry package id, version, schema version, and digest",
        ),
        (
            "standalone_export",
            true,
            "artifact is a deployment export distinct from Canon internal registry caches",
        ),
        (
            "mutable_internal_cache",
            false,
            "search-index exports are not used as Canon derived lookup caches",
        ),
    ];

    for (capability, enabled, description) in capabilities {
        conn.execute(
            "INSERT INTO capabilities (capability, enabled, description) VALUES (?, ?, ?)",
            params![capability, if enabled { 1_i64 } else { 0_i64 }, description],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn insert_search_scoring_spec(conn: &Connection, path: &Path) -> Result<(), Refusal> {
    let tiers = [
        ("exact", 100, "normalized key equals query key"),
        ("prefix", 80, "normalized key starts with query key"),
        ("contains", 60, "normalized key contains query key"),
        ("reverse_contains", 50, "query key contains normalized key"),
        ("text_contains", 40, "raw alias contains raw query text"),
    ];
    for (tier, score, description) in tiers {
        conn.execute(
            "INSERT INTO scoring_tiers (tier, score, description) VALUES (?, ?, ?)",
            params![tier, score, description],
        )
        .map_err(|error| io_refusal(path, error))?;
    }

    let field_weights = [
        ("alias", 1.0_f64),
        ("canonical_id", 1.0),
        ("canonical_iri", 1.0),
    ];
    for (field, weight) in field_weights {
        conn.execute(
            "INSERT INTO field_weights (field, weight) VALUES (?, ?)",
            params![field, weight],
        )
        .map_err(|error| io_refusal(path, error))?;
    }

    let alias_kind_weights = [
        ("id", 1.10_f64),
        ("name", 1.05),
        ("short", 1.04),
        ("ticker", 1.04),
        ("variant", 1.00),
        ("alias", 1.00),
        ("key", 1.00),
    ];
    for (alias_kind, weight) in alias_kind_weights {
        conn.execute(
            "INSERT INTO alias_kind_weights (alias_kind, weight) VALUES (?, ?)",
            params![alias_kind, weight],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn insert_entities(conn: &Connection, entities: &[EntityRow], path: &Path) -> Result<(), Refusal> {
    for entity in entities {
        conn.execute(
            "INSERT INTO entities (canonical_id, canonical_iri, canonical_type, display_name, normalized_display_key, alias_count) VALUES (?, ?, ?, ?, ?, ?)",
            params![
                entity.canonical_id,
                entity.canonical_iri,
                entity.canonical_type,
                entity.display_name,
                entity.normalized_display_key,
                entity.alias_count as i64,
            ],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn insert_aliases(conn: &Connection, rows: &[ExportRow], path: &Path) -> Result<(), Refusal> {
    for row in rows {
        conn.execute(
            "INSERT INTO aliases (alias, normalized_key, alias_kind, canonical_id, canonical_iri, canonical_type, rule_id, match_source, source_file, entry_order, registry_id, registry_version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                row.input,
                row.normalized_key,
                row.alias_kind,
                row.canonical_id,
                row.canonical_iri,
                row.canonical_type,
                row.rule_id,
                row.match_source,
                row.source_file,
                row.entry_order as i64,
                row.registry_id,
                row.registry_version,
            ],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    conn.execute(
        "INSERT INTO aliases_fts (rowid, alias, normalized_key, canonical_id, canonical_iri) SELECT id, alias, normalized_key, canonical_id, canonical_iri FROM aliases WHERE alias_kind <> 'superseded-id'",
        [],
    )
    .map_err(|error| io_refusal(path, error))?;
    Ok(())
}

fn insert_external_keys(conn: &Connection, rows: &[ExportRow], path: &Path) -> Result<(), Refusal> {
    let mut keys = BTreeSet::new();
    for row in rows {
        keys.insert((
            row.canonical_type.clone(),
            row.canonical_id.clone(),
            row.canonical_type.clone(),
            row.canonical_id.clone(),
            row.canonical_iri.clone(),
            "canonical_id".to_string(),
        ));
        if matches!(row.alias_kind.as_str(), "id" | "key" | "ticker") {
            keys.insert((
                row.canonical_type.clone(),
                row.canonical_id.clone(),
                row.alias_kind.clone(),
                row.input.clone(),
                row.canonical_iri.clone(),
                "alias".to_string(),
            ));
        }
    }
    // Authoritative keys a session committed, under the namespace their rule id
    // names (as in the key crosswalk). A row listed above already stands.
    let mut listed = keys
        .iter()
        .map(|(kind, id, namespace, value, _, _)| {
            (kind.clone(), id.clone(), namespace.clone(), value.clone())
        })
        .collect::<BTreeSet<_>>();
    for row in rows {
        let Some(namespace) = key_namespace_of(&row.rule_id) else {
            continue;
        };
        if listed.insert((
            row.canonical_type.clone(),
            row.canonical_id.clone(),
            namespace.clone(),
            row.input.clone(),
        )) {
            keys.insert((
                row.canonical_type.clone(),
                row.canonical_id.clone(),
                namespace,
                row.input.clone(),
                row.canonical_iri.clone(),
                "session_key".to_string(),
            ));
        }
    }
    for (canonical_type, canonical_id, key_namespace, key_value, canonical_iri, source) in keys {
        conn.execute(
            "INSERT INTO external_keys (canonical_type, canonical_id, key_namespace, key_value, canonical_iri, source) VALUES (?, ?, ?, ?, ?, ?)",
            params![canonical_type, canonical_id, key_namespace, key_value, canonical_iri, source],
        )
        .map_err(|error| io_refusal(path, error))?;
    }
    Ok(())
}

fn insert_entity_context(
    conn: &Connection,
    cards: &[RegistryEntityCard],
    path: &Path,
) -> Result<(), Refusal> {
    for card in cards {
        for (kind, counterparts) in [
            ("part_of", &card.part_of),
            ("unit", &card.units),
            ("distinct", &card.distinct),
        ] {
            for counterpart in counterparts {
                conn.execute(
                    "INSERT INTO entity_context (canonical_id, kind, counterpart_id, counterpart_name) VALUES (?, ?, ?, ?)",
                    params![
                        card.id,
                        kind,
                        counterpart.id,
                        counterpart.name,
                    ],
                )
                .map_err(|error| io_refusal(path, error))?;
            }
        }
    }
    Ok(())
}

const RESET_SEARCH_INDEX_SCHEMA: &str = r#"
DROP TABLE IF EXISTS aliases_fts;
DROP TABLE IF EXISTS alias_kind_weights;
DROP TABLE IF EXISTS field_weights;
DROP TABLE IF EXISTS scoring_tiers;
DROP TABLE IF EXISTS capabilities;
DROP TABLE IF EXISTS external_keys;
DROP TABLE IF EXISTS entity_context;
DROP TABLE IF EXISTS aliases;
DROP TABLE IF EXISTS entities;
DROP TABLE IF EXISTS metadata;
"#;

const SEARCH_INDEX_SCHEMA: &str = r#"
CREATE TABLE metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE entities (
    canonical_id TEXT NOT NULL,
    canonical_iri TEXT NOT NULL,
    canonical_type TEXT NOT NULL,
    display_name TEXT NOT NULL,
    normalized_display_key TEXT NOT NULL,
    alias_count INTEGER NOT NULL,
    PRIMARY KEY (canonical_type, canonical_id)
);

CREATE TABLE aliases (
    id INTEGER PRIMARY KEY,
    alias TEXT NOT NULL,
    normalized_key TEXT NOT NULL,
    alias_kind TEXT NOT NULL,
    canonical_id TEXT NOT NULL,
    canonical_iri TEXT NOT NULL,
    canonical_type TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    match_source TEXT NOT NULL,
    source_file TEXT NOT NULL,
    entry_order INTEGER NOT NULL,
    registry_id TEXT NOT NULL,
    registry_version TEXT NOT NULL
);

CREATE INDEX idx_aliases_normalized_key ON aliases(normalized_key);
CREATE INDEX idx_aliases_canonical_iri ON aliases(canonical_iri);
CREATE INDEX idx_aliases_kind_key ON aliases(alias_kind, normalized_key);

CREATE TABLE external_keys (
    canonical_type TEXT NOT NULL,
    canonical_id TEXT NOT NULL,
    key_namespace TEXT NOT NULL,
    key_value TEXT NOT NULL,
    canonical_iri TEXT NOT NULL,
    source TEXT NOT NULL,
    PRIMARY KEY (canonical_type, canonical_id, key_namespace, key_value)
);

CREATE INDEX idx_external_keys_lookup ON external_keys(key_namespace, key_value);

CREATE TABLE entity_context (
    canonical_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('distinct', 'unit', 'part_of')),
    counterpart_id TEXT,
    counterpart_name TEXT NOT NULL,
    PRIMARY KEY (canonical_id, kind, counterpart_id, counterpart_name)
);

CREATE TABLE capabilities (
    capability TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    description TEXT NOT NULL
);

CREATE TABLE scoring_tiers (
    tier TEXT PRIMARY KEY,
    score INTEGER NOT NULL,
    description TEXT NOT NULL
);

CREATE TABLE field_weights (
    field TEXT PRIMARY KEY,
    weight REAL NOT NULL
);

CREATE TABLE alias_kind_weights (
    alias_kind TEXT PRIMARY KEY,
    weight REAL NOT NULL
);

CREATE VIRTUAL TABLE aliases_fts
USING fts5(alias, normalized_key, canonical_id, canonical_iri, content='aliases', content_rowid='id');
"#;

fn hash_backend_export(
    format: RegistryExportFormat,
    snapshot: &RegistryExportSnapshot,
) -> Result<String, Refusal> {
    let mut value = json!({
        "format": format.as_str(),
        "registry": registry_hash_identity(&snapshot.registry),
        "package": &snapshot.package,
        "filters": &snapshot.filters,
        "rows": &snapshot.rows,
        "entities": &snapshot.entities,
    });
    if format.is_parquet() {
        value["physical_encoding"] = json!("parquet");
    }
    hash_json_value(&value)
}

fn hash_snapshot(
    registry: &RegistryMeta,
    package: &RegistryExportPackage,
    filters: &RegistryExportFilters,
    rows: &[ExportRow],
    entities: &[EntityRow],
) -> Result<String, Refusal> {
    let value = json!({
        "registry": registry_hash_identity(registry),
        "package": package,
        "filters": filters,
        "rows": rows,
        "entities": entities,
    });
    hash_json_value(&value)
}

fn hash_rows_only(rows: &[ExportRow]) -> Result<String, Refusal> {
    hash_json_value(&json!({ "rows": rows }))
}

fn registry_hash_identity(registry: &RegistryMeta) -> serde_json::Value {
    json!({
        "id": registry.id,
        "version": registry.version,
    })
}

fn hash_json_value(value: &serde_json::Value) -> Result<String, Refusal> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        parse_refusal(
            "Failed to serialize registry export hash input",
            json!({ "error": error.to_string() }),
            "Rerun canon registry export after validating registry JSON",
        )
    })?;
    Ok(format!("blake3:{}", blake3::hash(&bytes).to_hex()))
}

pub fn normalize_search_key(value: &str) -> String {
    value
        .chars()
        .filter_map(|ch| {
            if ch.is_ascii_alphanumeric() {
                Some(ch.to_ascii_uppercase())
            } else {
                None
            }
        })
        .collect()
}

fn infer_alias_kind(
    input: &str,
    canonical_id: &str,
    canonical_type: &str,
    rule_id: &str,
) -> String {
    let rule = rule_id.to_ascii_uppercase();
    let canonical_type_upper = canonical_type.to_ascii_uppercase();
    // A retired id resolves on an exact hit only: it must be classed before the
    // NAME / ALIAS tests, which its rule_id would satisfy.
    if rule.ends_with("SUPERSEDED_ID_ALIAS") {
        return "superseded-id".to_string();
    }
    if normalize_search_key(input) == normalize_search_key(canonical_id) {
        return "id".to_string();
    }
    if rule.contains("TICKER") || canonical_type_upper == "TICKER" {
        return "ticker".to_string();
    }
    if rule.contains("SHORT") {
        return "short".to_string();
    }
    if rule.contains("NAME") || rule.contains("TRUST") {
        return "name".to_string();
    }
    if rule.contains("VARIANT") || rule.contains("ALIAS") || rule.contains("BRAND") {
        return "variant".to_string();
    }
    if looks_like_key(input) {
        return "key".to_string();
    }
    "alias".to_string()
}

fn infer_match_source(rule_id: &str) -> String {
    let rule = rule_id.to_ascii_uppercase();
    if rule.contains("BRAND") {
        "registry_brand".to_string()
    } else if rule.contains("CANON") {
        "canon".to_string()
    } else {
        "registry_exact".to_string()
    }
}

fn looks_like_key(value: &str) -> bool {
    let value = ascii_trim(value);
    !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == ':')
        && value.chars().any(|ch| ch.is_ascii_digit())
}

fn alias_display_rank(alias_kind: &str) -> u8 {
    match alias_kind {
        "name" => 0,
        "id" => 1,
        "short" | "ticker" => 2,
        "variant" | "alias" => 3,
        "key" => 4,
        _ => 5,
    }
}

fn canonical_iri(canonical_id: &str, prefix: &str) -> String {
    if canonical_id.starts_with(prefix)
        || canonical_id.starts_with("cmdrvl:")
        || canonical_id.starts_with("urn:")
        || canonical_id.contains("://")
    {
        canonical_id.to_string()
    } else {
        format!("{prefix}{canonical_id}")
    }
}

fn sorted_unique(values: Vec<String>) -> Vec<String> {
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn ascii_trim(value: &str) -> &str {
    value.trim_matches(|ch: char| ch.is_ascii_whitespace())
}

fn dbt_seed_name(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("canon_registry_seed")
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn ensure_parent_dir(path: &Path) -> Result<(), Refusal> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| io_refusal(parent, error))?;
    }
    Ok(())
}

fn io_refusal(path: &Path, error: impl std::error::Error) -> Refusal {
    Refusal {
        code: RefusalCode::EIo,
        message: format!("Registry export failed at '{}': {}", path.display(), error),
        detail: json!({
            "path": path.display().to_string(),
            "error": error.to_string(),
        }),
        next_command: Some(
            "Check output paths and permissions, then rerun canon registry export".to_string(),
        ),
    }
}

fn normalize_export_temporal_scope(
    valid_at: &str,
    known_as_of: &str,
) -> Result<ExportTemporalScope, Refusal> {
    let valid_at = normalized_non_empty(valid_at, "valid_at")?;
    let known_as_of = normalized_non_empty(known_as_of, "known_as_of")?;
    let valid_timeless = valid_at.eq_ignore_ascii_case("timeless");
    let known_timeless = known_as_of.eq_ignore_ascii_case("timeless");
    match (valid_timeless, known_timeless) {
        (true, true) => Ok(ExportTemporalScope {
            mode: "timeless",
            valid_at: "timeless".to_string(),
            known_as_of: "timeless".to_string(),
            precision: "not_applicable",
        }),
        (true, false) | (false, true) => Err(parse_refusal(
            "temporal export timeless mode must set both valid_at and known_as_of to timeless",
            json!({
                "valid_at": valid_at,
                "known_as_of": known_as_of,
            }),
            "Use valid_at=timeless and known_as_of=timeless, or provide two RFC3339 instants",
        )),
        (false, false) => Ok(ExportTemporalScope {
            mode: "as_of",
            valid_at: canonical_export_instant(&valid_at, "valid_at")?,
            known_as_of: canonical_export_instant(&known_as_of, "known_as_of")?,
            precision: "instant",
        }),
    }
}

fn canonical_export_instant(value: &str, field: &str) -> Result<String, Refusal> {
    if is_date_only(value) {
        return Err(parse_refusal(
            "temporal export instants must not fabricate timestamps from date-only disclosures",
            json!({ "field": field, "value": value }),
            "Provide an RFC3339 instant with an explicit timezone, or use timeless mode",
        ));
    }
    let parsed = DateTime::parse_from_rfc3339(value).map_err(|error| {
        parse_refusal(
            "temporal export instants must be RFC3339 with an explicit timezone",
            json!({ "field": field, "value": value, "error": error.to_string() }),
            "Provide an RFC3339 instant such as 2026-07-10T12:00:00Z",
        )
    })?;
    Ok(parsed
        .with_timezone(&Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true))
}

fn normalized_blake3_digest(value: &str, field: &str) -> Result<String, Refusal> {
    let value = normalized_non_empty(value, field)?;
    let Some(hex) = value.strip_prefix("blake3:") else {
        return Err(parse_refusal(
            "temporal export digest must use blake3:<hex> encoding",
            json!({ "field": field, "value": value }),
            "Pass the compiled temporal snapshot digest from the temporal compile artifact",
        ));
    };
    if hex.len() == 64 && hex.chars().all(|character| character.is_ascii_hexdigit()) {
        return Ok(format!("blake3:{}", hex.to_ascii_lowercase()));
    }
    Err(parse_refusal(
        "temporal export digest must contain a 64-character hex digest",
        json!({ "field": field, "value": value }),
        "Pass the compiled temporal snapshot digest from the temporal compile artifact",
    ))
}

fn normalized_non_empty(value: &str, field: &str) -> Result<String, Refusal> {
    let normalized = value.trim().to_string();
    if normalized.is_empty() {
        return Err(parse_refusal(
            "temporal export metadata field is required",
            json!({ "field": field }),
            "Provide all temporal projection metadata fields",
        ));
    }
    Ok(normalized)
}

fn is_date_only(value: &str) -> bool {
    value.len() == "YYYY-MM-DD".len()
        && value.chars().enumerate().all(|(index, character)| {
            if matches!(index, 4 | 7) {
                character == '-'
            } else {
                character.is_ascii_digit()
            }
        })
}

fn parse_refusal(message: &str, detail: serde_json::Value, next_command: &str) -> Refusal {
    Refusal {
        code: RefusalCode::EParse,
        message: message.to_string(),
        detail,
        next_command: Some(next_command.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_search_key;

    #[test]
    fn search_key_is_ascii_upper_alnum_only() {
        assert_eq!(
            normalize_search_key("Wells Fargo 2020-C58"),
            "WELLSFARGO2020C58"
        );
        assert_eq!(normalize_search_key("wfcm-2020_c58"), "WFCM2020C58");
        assert_eq!(normalize_search_key(" café "), "CAF");
    }
}

#[cfg(test)]
mod key_crosswalk_tests {
    use super::*;

    fn row(input: &str, canonical_id: &str, rule_id: &str) -> ExportRow {
        ExportRow {
            namespace: None,
            input: input.to_string(),
            normalized_key: normalize_search_key(input),
            canonical_id: canonical_id.to_string(),
            canonical_iri: format!("cmdrvl:{canonical_id}"),
            canonical_type: "firm".to_string(),
            alias_kind: "alias".to_string(),
            rule_id: rule_id.to_string(),
            match_source: "registry".to_string(),
            registry_id: "r".to_string(),
            registry_version: "1".to_string(),
            source_file: "f.json".to_string(),
            entry_order: 0,
        }
    }

    #[test]
    fn key_namespace_comes_from_the_rule_id_only() {
        assert_eq!(key_namespace_of("SESSION_KEY_CIK").as_deref(), Some("cik"));
        assert_eq!(key_namespace_of("SESSION_KEY_").as_deref(), None);
        assert_eq!(key_namespace_of("SESSION_TIER_A"), None);
        assert_eq!(key_namespace_of("MANUAL"), None);
    }

    #[test]
    fn crosswalk_has_one_row_per_id_and_one_column_per_namespace() {
        let rows = vec![
            row("Zeta Corp", "ORG-002", "SESSION_TIER_A"),
            row("222", "ORG-002", "SESSION_KEY_CIK"),
            row("CANONFIXT0000000BB37", "ORG-002", "SESSION_KEY_LEI"),
            row("Alpha Corp", "ORG-001", "MANUAL"),
            row("111", "ORG-001", "SESSION_KEY_CIK"),
            row("Beta Corp", "ORG-003", "MANUAL"),
        ];
        let (header, table) = render_key_crosswalk(&rows);
        assert_eq!(
            header,
            [
                "canonical_id",
                "canonical_type",
                "primary_name",
                "cik",
                "lei"
            ]
        );
        assert_eq!(
            table,
            vec![
                vec!["ORG-001", "firm", "Alpha Corp", "111", ""],
                vec![
                    "ORG-002",
                    "firm",
                    "Zeta Corp",
                    "222",
                    "CANONFIXT0000000BB37"
                ],
            ],
            "ORG-003 holds no key, so it has no crosswalk row"
        );
    }

    #[test]
    fn many_values_of_one_namespace_join_in_sorted_order_and_input_order_is_irrelevant() {
        let forward = vec![
            row("Alpha", "ORG-001", "MANUAL"),
            row("900", "ORG-001", "SESSION_KEY_CIK"),
            row("100", "ORG-001", "SESSION_KEY_CIK"),
        ];
        let mut reversed = forward.clone();
        reversed.reverse();
        let (_, first) = render_key_crosswalk(&forward);
        let (_, second) = render_key_crosswalk(&reversed);
        assert_eq!(first, second);
        assert_eq!(first[0][3], "100;900");
    }

    #[test]
    fn a_key_value_never_becomes_the_primary_name() {
        let rows = vec![row("111", "ORG-001", "SESSION_KEY_CIK")];
        let (_, table) = render_key_crosswalk(&rows);
        assert_eq!(table[0][2], "", "an ID with only key aliases has no name");
    }

    #[test]
    fn rows_without_key_aliases_yield_a_header_and_no_rows() {
        let (header, table) = render_key_crosswalk(&[row("Alpha", "ORG-001", "MANUAL")]);
        assert_eq!(header, ["canonical_id", "canonical_type", "primary_name"]);
        assert!(table.is_empty());
    }
}
