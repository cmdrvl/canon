//! Prepare-stage input contract and profile field projection.
//!
//! This module owns only the row-to-observation contract for `canon entity
//! prepare`: validate profile-required fields, decode side-surface JSON fields,
//! and keep `source_row_id` as provenance instead of identity evidence.

use crate::entity::{
    CANON_ENTITY_PREPARE_VERSION, CANON_ENTITY_PREPARE_VERSION_V1, EntityArtifactMetadata,
    EntityArtifactMetadataV1, EntityArtifactStageV1, EntityInputReference, EntityNamekitReference,
    EntityPatchSetReference, EntityProfileDocument, EntityProfileReference, EntityRegistrySnapshot,
    EntityStrategyReference,
    error::EntityRefusalKind,
    profile::entity_profile_package_projection_from_bytes,
    profile_package::{
        self, EntityProfileExecutionRequest, EntityProfilePackage, EntityProfilePackageExecution,
        EntityProfilePackageRunRequest, EntityProfileRecordInputFormat, ProfileCapability,
    },
    schema::{
        entity_v1_contract_for_stage, entity_v1_schema_reference, entity_v1_workdir_layout,
        finalize_entity_v1_self_hash, validate_artifact_v1_core_contract,
    },
    stream::{
        EntityStreamChunkMetadata, EntityStreamFormat, EntityStreamInput,
        EntityStreamRowProvenance, EntityStreamStage, EntityStreamTelemetry,
        deterministic_chunk_metadata, stream_telemetry,
    },
    surface_id::{SurfaceIdMaterial, derive_surface_ids},
};
use crate::namekit::{
    legal_suffix::{
        LegalSuffixAnalysis, LegalSuffixProfile, analyze_legal_suffixes, normalize_legal_forms,
        normalize_legal_forms_with_bare,
    },
    normalize::{
        NamekitNormalization, fold_initialisms, normalize_normality,
        normalize_openrefine_fingerprint,
    },
    security_tail::{
        NAMEKIT_FOOTNOTE_MARKS_VERSION, NAMEKIT_SECURITY_TAIL_VERSION, strip_footnote_marks,
        strip_security_tail,
    },
    tokenize::{NamekitTokenization, tokenize_sorted_unique},
};
use crate::{InputFormat, InputValues, Mapping, Refusal, Registry, lookup, registry, witness};
use csv::{ReaderBuilder, StringRecord};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_PREPARE_ROWS_PER_CHUNK: u64 = 1024;
const MAX_PREPARE_PROVENANCE_SAMPLES: usize = 16;
const MAX_SURFACE_PROVENANCE_SAMPLES: usize = 8;
const PREPARE_NAMEKIT_VERSION: &str = "namekit.v0";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PrepareFieldMapping {
    #[serde(default)]
    pub primary_surface_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_surface_normalized_view: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_surfaces_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mention_surfaces_field: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub anchor_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub normalized_view_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placeholder_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance_fields: Vec<String>,
    /// Composite surface key: normalized view names or context/provenance
    /// fields whose values together identify one surface. Empty keeps the
    /// default single canonical-view key. Profiles whose identity is not a
    /// display name (for example instruments) must not collapse rows that
    /// share a title but differ in identifiers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surface_key_fields: Vec<String>,
    /// Required fields whose column must exist but whose value may be empty
    /// on a row (an absent identifier, not a malformed row).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nullable_fields: Vec<String>,
}

impl PrepareFieldMapping {
    pub fn cmbs_tenant_label() -> Self {
        Self {
            primary_surface_fields: vec!["raw_tenant_name".to_string()],
            canonical_surface_normalized_view: None,
            alias_surfaces_field: Some("alias_surfaces_json".to_string()),
            mention_surfaces_field: Some("mention_surfaces_json".to_string()),
            anchor_fields: BTreeMap::new(),
            normalized_view_fields: BTreeMap::new(),
            placeholder_values: Vec::new(),
            context_fields: vec![
                "deal_id".to_string(),
                "loan_id".to_string(),
                "property_id".to_string(),
            ],
            provenance_fields: vec![
                "source_row_id".to_string(),
                "deal_id".to_string(),
                "loan_id".to_string(),
                "property_id".to_string(),
            ],
            surface_key_fields: Vec::new(),
            nullable_fields: Vec::new(),
        }
    }

    pub fn regab_firm_identity() -> Self {
        Self {
            primary_surface_fields: vec!["org_name".to_string()],
            canonical_surface_normalized_view: None,
            alias_surfaces_field: Some("alias_surfaces_json".to_string()),
            mention_surfaces_field: Some("mention_surfaces_json".to_string()),
            anchor_fields: BTreeMap::from([
                ("cik".to_string(), "filing_cik".to_string()),
                ("accession".to_string(), "accession".to_string()),
            ]),
            normalized_view_fields: BTreeMap::new(),
            placeholder_values: Vec::new(),
            context_fields: vec![
                "dataset".to_string(),
                "field_name".to_string(),
                "role_context".to_string(),
                "capacity".to_string(),
                "subject_role".to_string(),
            ],
            provenance_fields: vec![
                "source_row_id".to_string(),
                "dataset".to_string(),
                "doc_id".to_string(),
                "accession".to_string(),
            ],
            surface_key_fields: Vec::new(),
            nullable_fields: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareInputContract {
    pub profile: EntityProfileReference,
    pub required_fields: Vec<String>,
    pub mapping: PrepareFieldMapping,
}

impl PrepareInputContract {
    pub fn new(
        profile: &EntityProfileDocument,
        mapping: PrepareFieldMapping,
    ) -> Result<Self, Refusal> {
        profile.validate().map_err(|error| error.to_refusal())?;
        validate_mapping(&mapping)?;

        Ok(Self {
            profile: profile.to_reference(),
            required_fields: profile.required_fields.clone(),
            mapping,
        })
    }

    pub fn for_builtin_profile(profile: &EntityProfileDocument) -> Result<Self, Refusal> {
        let mapping = profile.prepare.clone().ok_or_else(|| {
            EntityRefusalKind::Profile.to_refusal(
                "Entity profile has no prepare field mapping",
                json!({ "profile": profile.profile }),
                None,
            )
        })?;
        Self::new(profile, mapping)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedInputObservation {
    pub profile_id: String,
    pub row_number: usize,
    pub primary_surface: PreparedSurface,
    #[serde(default)]
    pub alias_surfaces: Vec<PreparedSurface>,
    #[serde(default)]
    pub mention_surfaces: Vec<PreparedSurface>,
    #[serde(default)]
    pub anchors: Vec<PreparedAnchor>,
    #[serde(default)]
    pub context: BTreeMap<String, Value>,
    #[serde(default)]
    pub provenance: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedSurface {
    pub value: String,
    pub field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PreparedAnchor {
    pub namespace: String,
    pub value: String,
    pub field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedSurfaceRecord {
    pub surface_id: String,
    pub profile_id: String,
    pub surface_key: String,
    pub primary_surface: String,
    pub normalized_views: BTreeMap<String, PreparedNormalizedView>,
    pub exact_lookup: PreparedExactLookup,
    pub raw_variants: Vec<String>,
    pub alias_surfaces: Vec<String>,
    pub mention_surfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<PreparedAnchor>,
    pub row_count: u64,
    pub deal_count: u64,
    pub provenance_samples: Vec<PreparedSurfaceProvenanceSample>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedNormalizedView {
    pub value: String,
    pub reason_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_tail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedExactLookup {
    pub status: PreparedExactLookupStatus,
    pub canonical_id: Option<String>,
    pub canonical_type: Option<String>,
    pub rule_id: Option<String>,
    pub matched_input: Option<String>,
    #[serde(default)]
    pub lookup_inputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_snapshot: Option<PrepareRegistrySnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreparedExactLookupStatus {
    Resolved,
    Unresolved,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PreparedSurfaceProvenanceSample {
    pub source_row_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_number: Option<usize>,
    pub provenance: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepareRunRequest<'a> {
    pub rows: &'a Path,
    pub profile: &'a str,
    pub registry: &'a Path,
    pub work_dir: &'a Path,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRunArtifact {
    pub version: String,
    pub artifact_content_hash: String,
    pub metadata: EntityArtifactMetadata,
    pub profile: EntityProfileReference,
    pub registry_snapshot: PrepareRegistrySnapshot,
    pub input: PrepareInputReference,
    pub summary: BTreeMap<String, u64>,
    pub streaming: PrepareStreamingDiagnostics,
    pub surfaces_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_rows: Vec<PrepareRowRejection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRegistrySnapshot {
    pub id: String,
    pub version: String,
    pub source: String,
    pub lookup_snapshot_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareInputReference {
    pub row_count: u64,
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareStreamOutput {
    pub observations: Vec<PreparedInputObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_rows: Vec<PrepareRowRejection>,
    pub diagnostics: PrepareStreamingDiagnostics,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareRowRejection {
    pub row_number: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_row_id: Option<String>,
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrepareProjectionOutput {
    observations: Vec<PreparedInputObservation>,
    rejected_rows: Vec<PrepareRowRejection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrepareSurfaceOutput {
    surfaces: Vec<PreparedSurfaceRecord>,
    rejected_rows: Vec<PrepareRowRejection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrepareStreamingDiagnostics {
    pub input: EntityStreamInput,
    pub chunks: Vec<EntityStreamChunkMetadata>,
    pub telemetry: EntityStreamTelemetry,
    pub provenance_samples: Vec<EntityStreamRowProvenance>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedPrepareProfile {
    pub document: EntityProfileDocument,
    pub content_hash: String,
    pub prepare_mapping: Option<PrepareFieldMapping>,
    pub package: Option<EntityProfilePackage>,
}

#[derive(Debug, Deserialize)]
struct RegistryJsonLite {
    id: String,
    version: String,
}

#[derive(Debug, Clone)]
struct PrepareRawRow {
    row_number: usize,
    values: BTreeMap<String, Value>,
}

impl PrepareRawRow {
    fn get(&self, field: &str) -> Option<&Value> {
        self.values.get(field)
    }

    fn required_scalar(&self, field: &str) -> Result<String, Refusal> {
        let Some(value) = self.get(field) else {
            return Err(input_contract_refusal(
                format!("Input row is missing required profile field '{field}'"),
                self.row_number,
                field,
                None,
                None,
            ));
        };

        scalar_string(value, self.row_number, field)?.ok_or_else(|| {
            input_contract_refusal(
                format!("Required profile field '{field}' must be non-empty"),
                self.row_number,
                field,
                Some(value),
                None,
            )
        })
    }
}

pub fn project_prepare_csv_reader<R: Read>(
    reader: R,
    delimiter: u8,
    contract: &PrepareInputContract,
) -> Result<Vec<PreparedInputObservation>, Refusal> {
    project_prepare_csv_reader_with_rejections(reader, delimiter, contract, false)
        .map(|output| output.observations)
}

fn project_prepare_csv_reader_with_rejections<R: Read>(
    reader: R,
    delimiter: u8,
    contract: &PrepareInputContract,
    collect_rejections: bool,
) -> Result<PrepareProjectionOutput, Refusal> {
    let mut reader = ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(true)
        .flexible(true)
        .from_reader(reader);
    let headers = reader
        .headers()
        .map_err(|error| {
            EntityRefusalKind::InputContract.to_refusal(
                "Failed to read prepare CSV headers",
                json!({ "error": error.to_string() }),
                None,
            )
        })?
        .iter()
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    validate_headers(&headers, contract)?;

    let mut observations = Vec::new();
    let mut rejected_rows = Vec::new();
    for (index, record) in reader.records().enumerate() {
        let row_number = index + 1;
        let record = match record {
            Ok(record) => record,
            Err(error) => {
                let refusal = EntityRefusalKind::InputContract.to_refusal(
                    "Failed to parse prepare CSV row",
                    json!({ "row_number": row_number, "error": error.to_string() }),
                    None,
                );
                if collect_rejections {
                    rejected_rows.push(prepare_row_rejection(row_number, None, refusal));
                    continue;
                }
                return Err(refusal);
            }
        };
        if blank_record(&record) {
            continue;
        }
        if record.len() != headers.len() {
            let refusal = EntityRefusalKind::InputContract.to_refusal(
                "Failed to parse prepare CSV row",
                json!({
                    "row_number": row_number,
                    "expected_fields": headers.len(),
                    "actual_fields": record.len()
                }),
                None,
            );
            let source_row_id = record
                .get(0)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned);
            if collect_rejections {
                rejected_rows.push(prepare_row_rejection(row_number, source_row_id, refusal));
                continue;
            }
            return Err(refusal);
        }
        let row = csv_row_to_raw(row_number, &headers, &record);
        observations.push(project_prepare_row(&row, contract)?);
    }

    Ok(PrepareProjectionOutput {
        observations,
        rejected_rows,
    })
}

pub fn project_prepare_jsonl_reader<R: BufRead>(
    mut reader: R,
    contract: &PrepareInputContract,
) -> Result<Vec<PreparedInputObservation>, Refusal> {
    project_prepare_jsonl_reader_with_rejections(&mut reader, contract, false)
        .map(|output| output.observations)
}

fn project_prepare_jsonl_reader_with_rejections<R: BufRead>(
    mut reader: R,
    contract: &PrepareInputContract,
    collect_rejections: bool,
) -> Result<PrepareProjectionOutput, Refusal> {
    let mut observations = Vec::new();
    let mut rejected_rows = Vec::new();
    let mut line = String::new();
    let mut row_number = 0usize;

    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).map_err(|error| {
            EntityRefusalKind::InputContract.to_refusal(
                "Failed to read prepare JSONL input",
                json!({ "error": error.to_string() }),
                None,
            )
        })?;
        if bytes_read == 0 {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }

        row_number += 1;
        let value = match serde_json::from_str::<Value>(&line) {
            Ok(value) => value,
            Err(error) => {
                let refusal = EntityRefusalKind::InputContract.to_refusal(
                    "Invalid prepare JSONL row",
                    json!({ "row_number": row_number, "error": error.to_string() }),
                    None,
                );
                if collect_rejections {
                    rejected_rows.push(prepare_row_rejection(row_number, None, refusal));
                    continue;
                }
                return Err(refusal);
            }
        };
        let Some(object) = value.as_object() else {
            let refusal = EntityRefusalKind::InputContract.to_refusal(
                "Prepare JSONL rows must be JSON objects",
                json!({ "row_number": row_number }),
                None,
            );
            if collect_rejections {
                rejected_rows.push(prepare_row_rejection(row_number, None, refusal));
                continue;
            }
            return Err(refusal);
        };
        let row = json_object_to_raw(row_number, object);
        observations.push(project_prepare_row(&row, contract)?);
    }

    Ok(PrepareProjectionOutput {
        observations,
        rejected_rows,
    })
}

pub fn load_prepare_profile(profile: &str) -> Result<EntityProfileDocument, Refusal> {
    Ok(load_prepare_profile_with_hash(profile)?.document)
}

pub fn load_prepare_profile_with_hash(profile: &str) -> Result<LoadedPrepareProfile, Refusal> {
    if Path::new(profile).exists() {
        let bytes = fs::read(profile).map_err(|error| {
            EntityRefusalKind::Profile.to_refusal(
                "Failed to read entity profile",
                json!({ "profile": profile, "error": error.to_string() }),
                None,
            )
        })?;
        if is_json_profile_path(profile) {
            let projection = entity_profile_package_projection_from_bytes(&bytes)
                .map_err(|error| error.to_refusal())?;
            Ok(LoadedPrepareProfile {
                document: projection.document,
                content_hash: projection.package_digest,
                prepare_mapping: Some(projection.prepare_mapping),
                package: Some(projection.package),
            })
        } else {
            let profile_source = String::from_utf8(bytes).map_err(|error| {
                EntityRefusalKind::Profile.to_refusal(
                    "Entity profile YAML is not UTF-8",
                    json!({ "profile": profile, "error": error.to_string() }),
                    None,
                )
            })?;
            let document = EntityProfileDocument::from_yaml_str(&profile_source)
                .map_err(|error| error.to_refusal())?;
            let prepare_mapping = document.prepare.clone();
            Ok(LoadedPrepareProfile {
                document,
                content_hash: witness::hash_bytes(profile_source.as_bytes()),
                prepare_mapping,
                package: None,
            })
        }
    } else {
        let profile_source = crate::entity::profiles::builtin_source(profile).ok_or_else(|| {
                EntityRefusalKind::Profile.to_refusal(
                    "Unknown entity prepare profile",
                    json!({
                        "profile": profile,
                        "available_profiles": crate::entity::profiles::BUILTIN_PROFILES.iter().map(|(id, _)| id).collect::<Vec<_>>()
                    }),
                    None,
                )
        })?;

        let document = EntityProfileDocument::from_yaml_str(profile_source)
            .map_err(|error| error.to_refusal())?;
        let prepare_mapping = document.prepare.clone();
        Ok(LoadedPrepareProfile {
            document,
            content_hash: witness::hash_bytes(profile_source.as_bytes()),
            prepare_mapping,
            package: None,
        })
    }
}

fn is_json_profile_path(profile: &str) -> bool {
    Path::new(profile)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

pub(crate) fn prepare_contract_for_loaded_profile(
    loaded_profile: &LoadedPrepareProfile,
) -> Result<PrepareInputContract, Refusal> {
    let mut contract = if let Some(mapping) = loaded_profile.prepare_mapping.clone() {
        PrepareInputContract::new(&loaded_profile.document, mapping)?
    } else {
        PrepareInputContract::for_builtin_profile(&loaded_profile.document)?
    };
    contract.profile.content_hash = Some(loaded_profile.content_hash.clone());
    Ok(contract)
}

pub fn project_prepare_path(
    rows: &Path,
    contract: &PrepareInputContract,
) -> Result<Vec<PreparedInputObservation>, Refusal> {
    // The streaming prepare pass records row-local parse failures in the prepare
    // artifact. Downstream run stages re-project only the retained observations;
    // a previously reported bad row must not turn that completed prepare into a
    // whole-run refusal when it is encountered again.
    project_prepare_path_with_rejections(rows, contract, true).map(|output| output.observations)
}

fn project_prepare_path_with_rejections(
    rows: &Path,
    contract: &PrepareInputContract,
    collect_rejections: bool,
) -> Result<PrepareProjectionOutput, Refusal> {
    let file = File::open(rows).map_err(|error| {
        EntityRefusalKind::InputContract.to_refusal(
            "Failed to read prepare input rows",
            json!({ "path": rows.display().to_string(), "error": error.to_string() }),
            None,
        )
    })?;

    match prepare_input_format(rows)? {
        PrepareInputFormat::Csv(delimiter) => project_prepare_csv_reader_with_rejections(
            file,
            delimiter,
            contract,
            collect_rejections,
        ),
        PrepareInputFormat::Jsonl => project_prepare_jsonl_reader_with_rejections(
            BufReader::new(file),
            contract,
            collect_rejections,
        ),
    }
}

pub fn stream_prepare_path(
    rows: &Path,
    contract: &PrepareInputContract,
    target_rows_per_chunk: u64,
) -> Result<PrepareStreamOutput, Refusal> {
    let format = prepare_input_format(rows)?;
    let projection = project_prepare_path_with_rejections(rows, contract, true)?;
    let observations = projection.observations;
    let rejected_rows = projection.rejected_rows;
    let byte_count = fs::metadata(rows)
        .map_err(|error| {
            io_budget_refusal(
                "Failed to inspect prepare input rows",
                rows,
                error.to_string(),
            )
        })?
        .len();
    let content_hash = witness::hash_file(rows).map_err(|error| {
        io_budget_refusal("Failed to hash prepare input rows", rows, error.to_string())
    })?;
    let input = EntityStreamInput::new(
        EntityStreamStage::Prepare,
        entity_stream_format(&format),
        rows.display().to_string(),
        content_hash,
        u64::try_from(observations.len() + rejected_rows.len())
            .expect("prepare row count fits u64"),
        byte_count,
    );
    let chunks = deterministic_chunk_metadata(&input, target_rows_per_chunk)?;
    let telemetry = stream_telemetry(&input, &chunks);
    let provenance_samples = prepare_stream_provenance_samples(&observations, &chunks);

    Ok(PrepareStreamOutput {
        observations,
        rejected_rows,
        diagnostics: PrepareStreamingDiagnostics {
            input,
            chunks,
            telemetry,
            provenance_samples,
        },
    })
}

pub fn run_prepare(request: PrepareRunRequest<'_>) -> Result<PrepareRunArtifact, Refusal> {
    run_prepare_with_target_rows_per_chunk(request, DEFAULT_PREPARE_ROWS_PER_CHUNK)
}

pub fn run_prepare_v1(request: PrepareRunRequest<'_>) -> Result<Value, Refusal> {
    run_prepare_v1_with_target_rows_per_chunk(request, DEFAULT_PREPARE_ROWS_PER_CHUNK)
}

pub fn run_prepare_v1_with_target_rows_per_chunk(
    request: PrepareRunRequest<'_>,
    target_rows_per_chunk: u64,
) -> Result<Value, Refusal> {
    let loaded_profile = load_prepare_profile_with_hash(request.profile)?;
    let contract = prepare_contract_for_loaded_profile(&loaded_profile)?;
    let stream_output = stream_prepare_path(request.rows, &contract, target_rows_per_chunk)?;
    let PrepareStreamOutput {
        observations,
        mut rejected_rows,
        diagnostics,
    } = stream_output;
    let registry_snapshot = load_prepare_registry_snapshot(request.registry)?;
    let surface_output = prepare_surface_records_for_loaded_profile_with_rejections(
        request.rows,
        &loaded_profile,
        &observations,
        true,
    )?;
    let mut surfaces = surface_output.surfaces;
    rejected_rows.extend(surface_output.rejected_rows);
    sort_rejections(&mut rejected_rows);
    assign_exact_lookups(&mut surfaces, request.registry, &registry_snapshot)?;
    let input = PrepareInputReference {
        row_count: diagnostics.input.row_count,
        content_hash: diagnostics.input.content_hash.clone(),
    };
    let summary = prepare_summary(
        diagnostics.input.row_count,
        &observations,
        &surfaces,
        &rejected_rows,
    );
    let surfaces_relative = PathBuf::from("prepare").join("surfaces.jsonl");
    let surfaces_path = surfaces_relative.to_string_lossy().into_owned();
    let metadata = prepare_artifact_metadata_v1(
        &contract,
        &registry_snapshot,
        &input,
        request.work_dir,
        prepare_namekit_reference(&contract, &loaded_profile.document),
    )?;

    let mut artifact = json!({
        "version": CANON_ENTITY_PREPARE_VERSION_V1,
        "artifact_content_hash": "",
        "metadata": metadata,
        "profile": contract.profile.clone(),
        "registry_snapshot": registry_snapshot,
        "input": input,
        "summary": summary,
        "streaming": diagnostics,
        "surfaces_path": surfaces_path
    });
    if !rejected_rows.is_empty() {
        artifact["rejected_rows"] = serde_json::to_value(&rejected_rows).map_err(|error| {
            EntityRefusalKind::ArtifactContract.to_refusal(
                "Failed to serialize prepare row rejections",
                json!({ "error": error.to_string() }),
                None,
            )
        })?;
    }
    finalize_entity_v1_self_hash(&mut artifact)?;
    validate_artifact_v1_core_contract(&artifact)?;

    let prepare_dir = request.work_dir.join("prepare");
    fs::create_dir_all(&prepare_dir).map_err(|error| {
        io_budget_refusal(
            "Failed to create entity prepare work directory",
            &prepare_dir,
            error.to_string(),
        )
    })?;
    write_surfaces_jsonl(&request.work_dir.join(&surfaces_relative), &surfaces)?;
    write_json_file(&prepare_dir.join("prepare.json"), &artifact)?;
    Ok(artifact)
}

pub fn run_prepare_with_target_rows_per_chunk(
    request: PrepareRunRequest<'_>,
    target_rows_per_chunk: u64,
) -> Result<PrepareRunArtifact, Refusal> {
    let loaded_profile = load_prepare_profile_with_hash(request.profile)?;
    let contract = prepare_contract_for_loaded_profile(&loaded_profile)?;
    let stream_output = stream_prepare_path(request.rows, &contract, target_rows_per_chunk)?;
    let PrepareStreamOutput {
        observations,
        mut rejected_rows,
        diagnostics,
    } = stream_output;
    let registry_snapshot = load_prepare_registry_snapshot(request.registry)?;
    let surface_output = prepare_surface_records_for_loaded_profile_with_rejections(
        request.rows,
        &loaded_profile,
        &observations,
        true,
    )?;
    let mut surfaces = surface_output.surfaces;
    rejected_rows.extend(surface_output.rejected_rows);
    sort_rejections(&mut rejected_rows);
    assign_exact_lookups(&mut surfaces, request.registry, &registry_snapshot)?;
    let input = PrepareInputReference {
        row_count: diagnostics.input.row_count,
        content_hash: diagnostics.input.content_hash.clone(),
    };
    let metadata = prepare_artifact_metadata(
        &contract,
        &registry_snapshot,
        &input,
        prepare_namekit_reference(&contract, &loaded_profile.document),
    )?;

    let prepare_dir = request.work_dir.join("prepare");
    fs::create_dir_all(&prepare_dir).map_err(|error| {
        io_budget_refusal(
            "Failed to create entity prepare work directory",
            &prepare_dir,
            error.to_string(),
        )
    })?;

    let surfaces_relative = PathBuf::from("prepare").join("surfaces.jsonl");
    let surfaces_path = request.work_dir.join(&surfaces_relative);
    write_surfaces_jsonl(&surfaces_path, &surfaces)?;

    let mut artifact = PrepareRunArtifact {
        version: CANON_ENTITY_PREPARE_VERSION.to_string(),
        artifact_content_hash: String::new(),
        metadata,
        profile: contract.profile.clone(),
        registry_snapshot,
        input,
        summary: prepare_summary(
            diagnostics.input.row_count,
            &observations,
            &surfaces,
            &rejected_rows,
        ),
        streaming: diagnostics,
        surfaces_path: surfaces_relative.to_string_lossy().into_owned(),
        rejected_rows,
    };
    artifact.artifact_content_hash = hash_artifact_without_self(&artifact)?;
    artifact.metadata.artifact_content_hash = artifact.artifact_content_hash.clone();

    let artifact_path = prepare_dir.join("prepare.json");
    write_json_file(&artifact_path, &artifact)?;
    Ok(artifact)
}

fn prepare_artifact_metadata(
    contract: &PrepareInputContract,
    registry_snapshot: &PrepareRegistrySnapshot,
    input: &PrepareInputReference,
    namekit: EntityNamekitReference,
) -> Result<EntityArtifactMetadata, Refusal> {
    let contract_bytes = serde_json::to_vec(contract).map_err(|error| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Failed to hash prepare field contract",
            json!({ "error": error.to_string() }),
            None,
        )
    })?;
    Ok(EntityArtifactMetadata {
        profile: contract.profile.clone(),
        strategy: EntityStrategyReference {
            id: format!("{}.prepare", contract.profile.id),
            version: contract.profile.version.clone(),
            content_hash: witness::hash_bytes(&contract_bytes),
        },
        registry_snapshot: EntityRegistrySnapshot {
            id: registry_snapshot.id.clone(),
            version: registry_snapshot.version.clone(),
            source: registry_snapshot.source.clone(),
            lookup_snapshot_hash: registry_snapshot.lookup_snapshot_hash.clone(),
            sidecar_snapshot_hash: None,
        },
        patch_namespace: contract.profile.patch_namespaces.aliases.clone(),
        input: Some(EntityInputReference {
            row_count: input.row_count,
            content_hash: input.content_hash.clone(),
        }),
        upstream_artifacts: Vec::new(),
        patch_set: Some(EntityPatchSetReference {
            content_hash: witness::hash_bytes(contract.profile.patch_namespaces.aliases.as_bytes()),
            paths: Vec::new(),
        }),
        namekit: Some(namekit),
        artifact_content_hash: String::new(),
    })
}

fn prepare_artifact_metadata_v1(
    contract: &PrepareInputContract,
    registry_snapshot: &PrepareRegistrySnapshot,
    input: &PrepareInputReference,
    work_dir: &Path,
    namekit: EntityNamekitReference,
) -> Result<EntityArtifactMetadataV1, Refusal> {
    let field_contract_hash = prepare_field_contract_hash(contract)?;
    let v1_contract = entity_v1_contract_for_stage(EntityArtifactStageV1::Prepare)?;
    Ok(EntityArtifactMetadataV1 {
        profile: contract.profile.clone(),
        strategy: EntityStrategyReference {
            id: format!("{}.prepare", contract.profile.id),
            version: contract.profile.version.clone(),
            content_hash: field_contract_hash,
        },
        registry_snapshot: EntityRegistrySnapshot {
            id: registry_snapshot.id.clone(),
            version: registry_snapshot.version.clone(),
            source: registry_snapshot.source.clone(),
            lookup_snapshot_hash: registry_snapshot.lookup_snapshot_hash.clone(),
            sidecar_snapshot_hash: None,
        },
        input: EntityInputReference {
            row_count: input.row_count,
            content_hash: input.content_hash.clone(),
        },
        patch_namespace: contract.profile.patch_namespaces.aliases.clone(),
        schema: entity_v1_schema_reference(v1_contract)?,
        workdir: entity_v1_workdir_layout(v1_contract, work_dir.display().to_string()),
        upstream_artifacts: Vec::new(),
        patch_set: Some(EntityPatchSetReference {
            content_hash: witness::hash_bytes(contract.profile.patch_namespaces.aliases.as_bytes()),
            paths: Vec::new(),
        }),
        namekit: Some(namekit),
        artifact_content_hash: String::new(),
    })
}

fn prepare_namekit_reference(
    contract: &PrepareInputContract,
    profile: &EntityProfileDocument,
) -> EntityNamekitReference {
    // A normalization upgrade can change postings with the same input and profile hashes.
    let mut operator_versions = contract
        .mapping
        .normalized_view_fields
        .keys()
        .filter_map(|name| profile.normalized_views.get(name))
        .flat_map(|view| &view.operators)
        .filter_map(|operator| match operator.as_str() {
            "strip_footnote_marks" => Some(NAMEKIT_FOOTNOTE_MARKS_VERSION),
            "strip_security_tail" => Some(NAMEKIT_SECURITY_TAIL_VERSION),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    operator_versions.insert(PREPARE_NAMEKIT_VERSION);
    let content = operator_versions.into_iter().collect::<Vec<_>>().join("\n");
    EntityNamekitReference {
        version: PREPARE_NAMEKIT_VERSION.to_string(),
        content_hash: witness::hash_bytes(content.as_bytes()),
    }
}

fn prepare_field_contract_hash(contract: &PrepareInputContract) -> Result<String, Refusal> {
    let contract_bytes = serde_json::to_vec(contract).map_err(|error| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Failed to hash prepare field contract",
            json!({ "error": error.to_string() }),
            None,
        )
    })?;
    Ok(witness::hash_bytes(&contract_bytes))
}

pub fn prepare_surface_records(
    observations: &[PreparedInputObservation],
) -> Result<Vec<PreparedSurfaceRecord>, Refusal> {
    prepare_surface_records_with_profile(None, &PrepareFieldMapping::default(), observations)
}

pub(crate) fn prepare_surface_records_with_profile(
    profile: Option<&EntityProfileDocument>,
    mapping: &PrepareFieldMapping,
    observations: &[PreparedInputObservation],
) -> Result<Vec<PreparedSurfaceRecord>, Refusal> {
    prepare_surface_records_with_profile_and_rejections(profile, mapping, observations, false)
        .map(|output| output.surfaces)
}

fn prepare_surface_records_with_profile_and_rejections(
    profile: Option<&EntityProfileDocument>,
    mapping: &PrepareFieldMapping,
    observations: &[PreparedInputObservation],
    collect_rejections: bool,
) -> Result<PrepareSurfaceOutput, Refusal> {
    let mut groups: BTreeMap<String, PreparedSurfaceAccumulator> = BTreeMap::new();
    let mut builtin_profiles = BTreeMap::new();
    let mut composite_profiles = std::collections::BTreeSet::new();
    let mut rejected_rows = Vec::new();
    let mut normalization_patterns = BTreeMap::new();

    for observation in observations {
        if profile.is_none() && !builtin_profiles.contains_key(&observation.profile_id) {
            let builtin = crate::entity::profiles::builtin_source(&observation.profile_id)
                .map(EntityProfileDocument::from_yaml_str)
                .transpose()
                .map_err(|error| error.to_refusal())?;
            builtin_profiles.insert(observation.profile_id.clone(), builtin);
        }
        let builtin = builtin_profiles
            .get(&observation.profile_id)
            .and_then(Option::as_ref);
        let selected = profile.or(builtin);
        let selected_mapping = builtin
            .and_then(|profile| profile.prepare.as_ref())
            .unwrap_or(mapping);
        let normalized_views = if let Some(profile) = selected {
            configured_normalized_views(
                profile,
                selected_mapping,
                observation,
                &mut normalization_patterns,
            )?
        } else {
            generic_normalized_views(&observation.primary_surface.value)
        };
        if marked_surface_id_view_name_from_views(&normalized_views).is_none() {
            let refusal = EntityRefusalKind::ArtifactContract.to_refusal(
                "Prepared surface must mark exactly one canonical normalized view",
                json!({
                    "profile_id": observation.profile_id,
                    "surface_key": observation.primary_surface.value,
                    "available_views": normalized_views.keys().collect::<Vec<_>>()
                }),
                None,
            );
            if collect_rejections {
                rejected_rows.push(prepare_row_rejection(
                    observation.row_number,
                    observation.provenance.get("source_row_id").cloned(),
                    refusal,
                ));
                continue;
            }
            return Err(refusal);
        }
        let core_value = core_view_value(&observation.profile_id, &normalized_views)
            .unwrap_or_else(|| observation.primary_surface.value.trim().to_string());
        let surface_key = if selected_mapping.surface_key_fields.is_empty() {
            format!("{}:{core_value}", observation.profile_id)
        } else {
            composite_profiles.insert(observation.profile_id.clone());
            composite_surface_key(selected_mapping, observation, &normalized_views)?
        };
        let accumulator = groups.entry(surface_key.clone()).or_insert_with(|| {
            PreparedSurfaceAccumulator::new(
                observation.profile_id.clone(),
                surface_key,
                BTreeMap::new(),
            )
        });
        accumulator.merge_normalized_views(normalized_views);
        accumulator.push(observation);
    }

    let mut surfaces = groups
        .into_values()
        .map(PreparedSurfaceAccumulator::finish)
        .collect::<Vec<_>>();
    assign_surface_ids(&mut surfaces, |surface| {
        composite_profiles.contains(&surface.profile_id)
    })?;
    surfaces.sort_by(|left, right| {
        left.surface_id
            .cmp(&right.surface_id)
            .then_with(|| left.surface_key.cmp(&right.surface_key))
    });
    Ok(PrepareSurfaceOutput {
        surfaces,
        rejected_rows,
    })
}

fn composite_surface_key(
    mapping: &PrepareFieldMapping,
    observation: &PreparedInputObservation,
    normalized_views: &BTreeMap<String, PreparedNormalizedView>,
) -> Result<String, Refusal> {
    let parts = mapping
        .surface_key_fields
        .iter()
        .map(|name| {
            normalized_views
                .get(name)
                .map(|view| view.value.clone())
                .or_else(|| {
                    prepared_context_string(observation, name)
                        .filter(|value| !is_placeholder_value(value, mapping))
                })
        })
        .collect::<Vec<_>>();
    let encoded = serde_json::to_string(&parts).map_err(|error| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Failed to encode composite surface key",
            json!({ "error": error.to_string() }),
            None,
        )
    })?;
    Ok(format!("{}:{encoded}", observation.profile_id))
}

pub(crate) fn prepare_surface_records_for_loaded_profile_tolerant(
    rows: &Path,
    loaded_profile: &LoadedPrepareProfile,
    observations: &[PreparedInputObservation],
) -> Result<Vec<PreparedSurfaceRecord>, Refusal> {
    prepare_surface_records_for_loaded_profile_with_rejections(
        rows,
        loaded_profile,
        observations,
        true,
    )
    .map(|output| output.surfaces)
}

fn prepare_surface_records_for_loaded_profile_with_rejections(
    rows: &Path,
    loaded_profile: &LoadedPrepareProfile,
    observations: &[PreparedInputObservation],
    collect_rejections: bool,
) -> Result<PrepareSurfaceOutput, Refusal> {
    let Some(package) = loaded_profile.package.as_ref() else {
        let contract = prepare_contract_for_loaded_profile(loaded_profile)?;
        return prepare_surface_records_with_profile_and_rejections(
            Some(&loaded_profile.document),
            &contract.mapping,
            observations,
            collect_rejections,
        );
    };
    let execution =
        execute_prepare_profile_package(rows, package, loaded_profile.content_hash.as_str())?;
    prepare_surface_records_from_profile_execution_with_rejections(
        observations,
        &execution,
        collect_rejections,
    )
}

fn execute_prepare_profile_package(
    rows: &Path,
    package: &EntityProfilePackage,
    expected_package_digest: &str,
) -> Result<EntityProfilePackageExecution, Refusal> {
    let rows_bytes = fs::read(rows).map_err(|error| {
        EntityRefusalKind::InputContract.to_refusal(
            "Failed to read entity profile package input rows",
            json!({
                "path": rows.display().to_string(),
                "error": error.to_string()
            }),
            None,
        )
    })?;
    let records_format = profile_record_format_for_path(rows)?;
    let mode = package
        .execution_modes
        .iter()
        .filter(|mode| {
            mode.required_capabilities
                .contains(&ProfileCapability::Prepare)
        })
        .max_by(|left, right| {
            left.field_paths
                .len()
                .cmp(&right.field_paths.len())
                .then_with(|| right.mode.cmp(&left.mode))
        })
        .ok_or_else(|| {
            EntityRefusalKind::Profile.to_refusal(
                "Entity profile package does not declare a prepare-capable mode",
                json!({
                    "profile": package.profile,
                    "available_modes": package.execution_modes
                        .iter()
                        .map(|mode| format!("{:?}", mode.mode))
                        .collect::<Vec<_>>()
                }),
                None,
            )
        })?;
    let request = EntityProfilePackageRunRequest {
        execution: EntityProfileExecutionRequest {
            mode: mode.mode,
            source_object_type: mode.source_object_type.clone(),
            target_object_type: mode.target_object_type.clone(),
            required_capabilities: vec![ProfileCapability::Prepare],
            required_outputs: Vec::new(),
        },
        expected_package_digest: Some(expected_package_digest.to_string()),
    };
    profile_package::execute_profile_package_records(package, &rows_bytes, records_format, &request)
        .map_err(profile_package_refusal)
}

pub(crate) fn prepare_sampled_surface_records_for_loaded_profile_tolerant(
    rows: &Path,
    loaded_profile: &LoadedPrepareProfile,
    observations: &[PreparedInputObservation],
    sampled_observations: &[PreparedInputObservation],
) -> Result<Vec<PreparedSurfaceRecord>, Refusal> {
    prepare_sampled_surface_records_for_loaded_profile_with_rejections(
        rows,
        loaded_profile,
        observations,
        sampled_observations,
        true,
    )
    .map(|output| output.surfaces)
}

fn prepare_sampled_surface_records_for_loaded_profile_with_rejections(
    rows: &Path,
    loaded_profile: &LoadedPrepareProfile,
    observations: &[PreparedInputObservation],
    sampled_observations: &[PreparedInputObservation],
    collect_rejections: bool,
) -> Result<PrepareSurfaceOutput, Refusal> {
    let Some(package) = loaded_profile.package.as_ref() else {
        return prepare_surface_records_for_loaded_profile_with_rejections(
            rows,
            loaded_profile,
            sampled_observations,
            collect_rejections,
        );
    };
    let mut execution =
        execute_prepare_profile_package(rows, package, &loaded_profile.content_hash)?;
    validate_profile_execution_row_count(observations.len(), &execution)?;
    let selected_rows = sampled_observations
        .iter()
        .map(|observation| observation.row_number)
        .collect::<std::collections::BTreeSet<_>>();
    // Package execution reads the retained input once. Select its matching rows
    // before zipping with sampled observations; never zip a sample with all rows.
    execution.records = execution
        .records
        .into_iter()
        .zip(observations)
        .filter(|(_, observation)| selected_rows.contains(&observation.row_number))
        .map(|(record, _)| record)
        .collect();
    prepare_surface_records_from_profile_execution_with_rejections(
        sampled_observations,
        &execution,
        collect_rejections,
    )
}

fn profile_record_format_for_path(path: &Path) -> Result<EntityProfileRecordInputFormat, Refusal> {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("csv") => Ok(EntityProfileRecordInputFormat::Csv),
        Some("jsonl" | "ndjson") => Ok(EntityProfileRecordInputFormat::Jsonl),
        Some(extension) => Err(EntityRefusalKind::InputContract.to_refusal(
            "Unsupported entity profile package input extension",
            json!({
                "path": path.display().to_string(),
                "extension": extension
            }),
            None,
        )),
        None => Err(EntityRefusalKind::InputContract.to_refusal(
            "Entity profile package input must declare a supported extension",
            json!({ "path": path.display().to_string() }),
            None,
        )),
    }
}

fn validate_profile_execution_row_count(
    observation_count: usize,
    execution: &EntityProfilePackageExecution,
) -> Result<(), Refusal> {
    if observation_count != execution.records.len() {
        return Err(EntityRefusalKind::InputContract.to_refusal(
            "Entity profile package execution row count does not match prepared observations",
            json!({
                "observations": observation_count,
                "execution_records": execution.records.len(),
                "profile": execution.profile
            }),
            None,
        ));
    }
    Ok(())
}

fn prepare_surface_records_from_profile_execution_with_rejections(
    observations: &[PreparedInputObservation],
    execution: &EntityProfilePackageExecution,
    collect_rejections: bool,
) -> Result<PrepareSurfaceOutput, Refusal> {
    validate_profile_execution_row_count(observations.len(), execution)?;

    let mut groups: BTreeMap<String, PreparedSurfaceAccumulator> = BTreeMap::new();
    let mut rejected_rows = Vec::new();
    for (observation, record) in observations.iter().zip(&execution.records) {
        if record.object_type != execution.plan.mode.source_object_type {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Entity profile package execution record object type changed",
                json!({
                    "profile": execution.profile,
                    "expected": execution.plan.mode.source_object_type,
                    "actual": record.object_type,
                    "ordinal": record.ordinal
                }),
                None,
            ));
        }
        let Some(canonical_value) = record.normalized_views.get(&execution.canonical_view) else {
            let refusal = EntityRefusalKind::Profile.to_refusal(
                "Entity profile package execution did not emit its canonical view",
                json!({
                    "profile": execution.profile,
                    "canonical_view": execution.canonical_view,
                    "ordinal": record.ordinal,
                    "available_views": record.normalized_views.keys().collect::<Vec<_>>()
                }),
                None,
            );
            if collect_rejections {
                rejected_rows.push(prepare_row_rejection(
                    observation.row_number,
                    observation.provenance.get("source_row_id").cloned(),
                    refusal,
                ));
                continue;
            }
            return Err(refusal);
        };
        if canonical_value.trim().is_empty() {
            let refusal = EntityRefusalKind::ArtifactContract.to_refusal(
                "Prepared surface canonical normalized view must be non-empty",
                json!({
                    "profile_id": observation.profile_id,
                    "canonical_view": execution.canonical_view,
                    "ordinal": record.ordinal
                }),
                None,
            );
            if collect_rejections {
                rejected_rows.push(prepare_row_rejection(
                    observation.row_number,
                    observation.provenance.get("source_row_id").cloned(),
                    refusal,
                ));
                continue;
            }
            return Err(refusal);
        }
        let normalized_views = record
            .normalized_views
            .iter()
            .map(|(view_name, value)| {
                let mut reason_codes = vec!["profile_package".to_string()];
                if view_name == &execution.canonical_view {
                    reason_codes.push("surface_id_view".to_string());
                }
                (
                    view_name.clone(),
                    PreparedNormalizedView {
                        value: value.clone(),
                        reason_codes,
                        removed_tail: None,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let surface_key = format!("{}:{canonical_value}", observation.profile_id);
        let accumulator = groups.entry(surface_key.clone()).or_insert_with(|| {
            PreparedSurfaceAccumulator::new(
                observation.profile_id.clone(),
                surface_key,
                BTreeMap::new(),
            )
        });
        accumulator.merge_normalized_views(normalized_views);
        accumulator.push(observation);
    }

    let mut surfaces = groups
        .into_values()
        .map(PreparedSurfaceAccumulator::finish)
        .collect::<Vec<_>>();
    assign_surface_ids(&mut surfaces, |_| false)?;
    surfaces.sort_by(|left, right| {
        left.surface_id
            .cmp(&right.surface_id)
            .then_with(|| left.surface_key.cmp(&right.surface_key))
    });
    Ok(PrepareSurfaceOutput {
        surfaces,
        rejected_rows,
    })
}

fn profile_package_refusal(error: profile_package::ProfileError) -> Refusal {
    EntityRefusalKind::Profile.to_refusal(
        "Entity profile package execution failed",
        json!({
            "code": format!("{:?}", error.code),
            "message": error.message
        }),
        None,
    )
}

#[derive(Debug)]
struct PreparedSurfaceAccumulator {
    profile_id: String,
    surface_key: String,
    normalized_views: BTreeMap<String, PreparedNormalizedView>,
    raw_variants: BTreeSet<String>,
    alias_surfaces: BTreeSet<String>,
    mention_surfaces: BTreeSet<String>,
    anchors: BTreeSet<PreparedAnchor>,
    deal_ids: BTreeSet<String>,
    provenance_samples: Vec<PreparedSurfaceProvenanceSample>,
    row_count: u64,
}

impl PreparedSurfaceAccumulator {
    fn new(
        profile_id: String,
        surface_key: String,
        normalized_views: BTreeMap<String, PreparedNormalizedView>,
    ) -> Self {
        Self {
            profile_id,
            surface_key,
            normalized_views,
            raw_variants: BTreeSet::new(),
            alias_surfaces: BTreeSet::new(),
            mention_surfaces: BTreeSet::new(),
            anchors: BTreeSet::new(),
            deal_ids: BTreeSet::new(),
            provenance_samples: Vec::new(),
            row_count: 0,
        }
    }

    fn push(&mut self, observation: &PreparedInputObservation) {
        self.row_count += 1;
        self.raw_variants
            .insert(observation.primary_surface.value.clone());
        self.alias_surfaces.extend(
            observation
                .alias_surfaces
                .iter()
                .map(|surface| surface.value.clone()),
        );
        self.mention_surfaces.extend(
            observation
                .mention_surfaces
                .iter()
                .map(|surface| surface.value.clone()),
        );
        self.anchors.extend(observation.anchors.iter().cloned());
        if let Some(deal_id) = observation.provenance.get("deal_id") {
            self.deal_ids.insert(deal_id.clone());
        } else if let Some(Value::String(deal_id)) = observation.context.get("deal_id") {
            self.deal_ids.insert(deal_id.clone());
        }
        let source_row_id = observation.provenance.get("source_row_id").cloned();
        self.provenance_samples
            .push(PreparedSurfaceProvenanceSample {
                row_number: source_row_id.is_none().then_some(observation.row_number),
                source_row_id,
                provenance: observation.provenance.clone(),
            });
    }

    fn merge_normalized_views(
        &mut self,
        normalized_views: BTreeMap<String, PreparedNormalizedView>,
    ) {
        for (name, view) in normalized_views {
            self.normalized_views
                .entry(name)
                .and_modify(|existing| {
                    if view.value < existing.value {
                        existing.value = view.value.clone();
                    }
                    let mut reason_codes = existing
                        .reason_codes
                        .iter()
                        .chain(view.reason_codes.iter())
                        .cloned()
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect::<Vec<_>>();
                    reason_codes.sort();
                    existing.reason_codes = reason_codes;
                    existing.removed_tail = match (
                        existing.removed_tail.as_deref(),
                        view.removed_tail.as_deref(),
                    ) {
                        (Some(left), Some(right)) if left != right => {
                            let mut tails = [left, right];
                            tails.sort_unstable();
                            Some(tails.join(" | "))
                        }
                        (Some(existing), _) => Some(existing.to_string()),
                        (None, incoming) => incoming.map(str::to_string),
                    };
                })
                .or_insert(view);
        }
    }

    fn finish(mut self) -> PreparedSurfaceRecord {
        self.provenance_samples.sort();
        self.provenance_samples
            .truncate(MAX_SURFACE_PROVENANCE_SAMPLES);
        let raw_variants = self.raw_variants.into_iter().collect::<Vec<_>>();
        let primary_surface = raw_variants.first().cloned().unwrap_or_default();
        let exact_lookup = PreparedExactLookup::unresolved(raw_variants.clone(), None);
        PreparedSurfaceRecord {
            surface_id: String::new(),
            profile_id: self.profile_id,
            surface_key: self.surface_key,
            primary_surface,
            normalized_views: self.normalized_views,
            exact_lookup,
            raw_variants,
            alias_surfaces: self.alias_surfaces.into_iter().collect(),
            mention_surfaces: self.mention_surfaces.into_iter().collect(),
            anchors: self.anchors.into_iter().collect(),
            row_count: self.row_count,
            deal_count: u64::try_from(self.deal_ids.len()).expect("deal count fits u64"),
            provenance_samples: self.provenance_samples,
        }
    }
}

impl PreparedExactLookup {
    fn unresolved(
        lookup_inputs: Vec<String>,
        registry_snapshot: Option<PrepareRegistrySnapshot>,
    ) -> Self {
        Self {
            status: PreparedExactLookupStatus::Unresolved,
            canonical_id: None,
            canonical_type: None,
            rule_id: None,
            matched_input: None,
            lookup_inputs,
            registry_snapshot,
        }
    }

    fn resolved(
        lookup_inputs: Vec<String>,
        matched_input: String,
        mapping: &Mapping,
        registry_snapshot: PrepareRegistrySnapshot,
    ) -> Self {
        Self {
            status: PreparedExactLookupStatus::Resolved,
            canonical_id: Some(mapping.canonical_id.clone()),
            canonical_type: Some(mapping.canonical_type.clone()),
            rule_id: Some(mapping.rule_id.clone()),
            matched_input: Some(matched_input),
            lookup_inputs,
            registry_snapshot: Some(registry_snapshot),
        }
    }

    fn from_mappings(
        lookup_inputs: Vec<String>,
        mappings: &BTreeMap<String, Mapping>,
        registry_snapshot: &PrepareRegistrySnapshot,
    ) -> Result<Self, Refusal> {
        let hits = lookup_inputs
            .iter()
            .filter_map(|input| mappings.get(input).map(|mapping| (input, mapping)))
            .collect::<Vec<_>>();

        let Some((matched_input, first_mapping)) = hits.first() else {
            return Ok(Self::unresolved(
                lookup_inputs,
                Some(registry_snapshot.clone()),
            ));
        };
        let matched_input = (*matched_input).clone();
        let first_mapping = (*first_mapping).clone();

        for (conflicting_input, conflicting_mapping) in hits.iter().skip(1) {
            if conflicting_mapping.canonical_id != first_mapping.canonical_id
                || conflicting_mapping.canonical_type != first_mapping.canonical_type
            {
                return Err(EntityRefusalKind::PatchConflict.to_refusal(
                    "Prepared surface raw variants resolve to conflicting registry entries",
                    json!({
                        "lookup_inputs": lookup_inputs.clone(),
                        "first": {
                            "input": matched_input.clone(),
                            "canonical_id": first_mapping.canonical_id,
                            "canonical_type": first_mapping.canonical_type,
                            "rule_id": first_mapping.rule_id
                        },
                        "conflicting": {
                            "input": (*conflicting_input).clone(),
                            "canonical_id": conflicting_mapping.canonical_id,
                            "canonical_type": conflicting_mapping.canonical_type,
                            "rule_id": conflicting_mapping.rule_id
                        },
                        "registry_snapshot": registry_snapshot
                    }),
                    None,
                ));
            }
        }
        drop(hits);

        Ok(Self::resolved(
            lookup_inputs,
            matched_input,
            &first_mapping,
            registry_snapshot.clone(),
        ))
    }
}

fn assign_surface_ids(
    surfaces: &mut [PreparedSurfaceRecord],
    composite_key: impl Fn(&PreparedSurfaceRecord) -> bool,
) -> Result<(), Refusal> {
    let materials = surfaces
        .iter()
        .map(|surface| {
            let material = surface_id_material(surface)?;
            Ok(if composite_key(surface) {
                material.with_surface_key(surface.surface_key.clone())
            } else {
                material
            })
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    let derived = derive_surface_ids(&materials)?;
    for (surface, derived) in surfaces.iter_mut().zip(derived) {
        surface.surface_id = derived.surface_id;
    }
    Ok(())
}

pub(crate) fn assign_exact_lookups(
    surfaces: &mut [PreparedSurfaceRecord],
    registry_dir: &Path,
    registry_snapshot: &PrepareRegistrySnapshot,
) -> Result<(), Refusal> {
    let registry = registry::load_registry(registry_dir).map_err(|error| {
        EntityRefusalKind::RegistrySnapshot.to_refusal(
            "Failed to load entity registry for exact prepare lookup",
            json!({
                "registry": registry_dir.display().to_string(),
                "error": error.to_string()
            }),
            None,
        )
    })?;
    let mappings = exact_registry_mappings(&registry, surfaces)?;

    for surface in surfaces {
        let lookup_inputs = exact_lookup_inputs(surface);
        surface.exact_lookup =
            PreparedExactLookup::from_mappings(lookup_inputs, &mappings, registry_snapshot)?;
    }

    Ok(())
}

fn exact_registry_mappings(
    registry: &Registry,
    surfaces: &[PreparedSurfaceRecord],
) -> Result<BTreeMap<String, Mapping>, Refusal> {
    let values = surfaces
        .iter()
        .flat_map(exact_lookup_inputs)
        .map(|input| (input, ()))
        .collect::<HashMap<_, _>>();

    let input_values = InputValues {
        values,
        special: HashMap::new(),
        format: InputFormat::Jsonl,
        delimiter: None,
        source_hash: None,
        source_bytes: None,
    };

    let resolved = lookup::resolve_values(registry, &input_values).map_err(|error| {
        EntityRefusalKind::RegistrySnapshot.to_refusal(
            "Failed to run exact registry lookup for prepared surfaces",
            json!({
                "registry_id": registry.meta.id,
                "registry_version": registry.meta.version,
                "error": error.to_string()
            }),
            None,
        )
    })?;

    Ok(resolved
        .mappings
        .into_iter()
        .map(|mapping| (mapping.input.clone(), mapping))
        .collect())
}

fn exact_lookup_inputs(surface: &PreparedSurfaceRecord) -> Vec<String> {
    surface
        .raw_variants
        .iter()
        .filter_map(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn surface_id_material(surface: &PreparedSurfaceRecord) -> Result<SurfaceIdMaterial, Refusal> {
    let view_name = marked_surface_id_view_name(surface).ok_or_else(|| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Prepared surface for external profile must mark exactly one canonical normalized view",
            json!({
                "profile_id": surface.profile_id,
                "surface_key": surface.surface_key,
                "available_views": surface.normalized_views.keys().collect::<Vec<_>>()
            }),
            None,
        )
    })?;
    let view = surface.normalized_views.get(&view_name).ok_or_else(|| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Prepared surface is missing the profile surface_id normalized view",
            json!({
                "profile_id": surface.profile_id,
                "surface_key": surface.surface_key,
                "view": view_name,
                "available_views": surface.normalized_views.keys().collect::<Vec<_>>()
            }),
            None,
        )
    })?;
    Ok(SurfaceIdMaterial::new(
        surface.profile_id.clone(),
        view_name,
        view.value.clone(),
        surface.raw_variants.clone(),
    ))
}

fn marked_surface_id_view_name(surface: &PreparedSurfaceRecord) -> Option<String> {
    marked_surface_id_view_name_from_views(&surface.normalized_views)
}

fn marked_surface_id_view_name_from_views(
    views: &BTreeMap<String, PreparedNormalizedView>,
) -> Option<String> {
    let mut candidates = views
        .iter()
        .filter(|(_, view)| {
            view.reason_codes
                .iter()
                .any(|reason| reason == "surface_id_view")
        })
        .map(|(view_name, _)| view_name.clone());
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first)
}

fn project_prepare_row(
    row: &PrepareRawRow,
    contract: &PrepareInputContract,
) -> Result<PreparedInputObservation, Refusal> {
    for field in &contract.required_fields {
        if contract.mapping.nullable_fields.contains(field) {
            if row.get(field).is_none() {
                return Err(input_contract_refusal(
                    format!("Input row is missing required profile field '{field}'"),
                    row.row_number,
                    field,
                    None,
                    None,
                ));
            }
            continue;
        }
        row.required_scalar(field)?;
    }

    let primary_surface = primary_surface(row, contract)?;
    let alias_surfaces = side_surfaces(row, contract.mapping.alias_surfaces_field.as_deref())?;
    let mention_surfaces = side_surfaces(row, contract.mapping.mention_surfaces_field.as_deref())?;
    let anchors = anchors(row, contract)?;
    let context = context(row, contract)?;
    let provenance = provenance(row, contract)?;

    Ok(PreparedInputObservation {
        profile_id: contract.profile.id.clone(),
        row_number: row.row_number,
        primary_surface,
        alias_surfaces,
        mention_surfaces,
        anchors,
        context,
        provenance,
    })
}

fn legal_normalized_view(raw: &str, operator: &str) -> PreparedNormalizedView {
    if operator == "preserve_legal_form" {
        let normalized = normalize_legal_forms(raw);
        return PreparedNormalizedView {
            value: normalized.normalized,
            reason_codes: normalized.steps,
            removed_tail: None,
        };
    }
    if operator == "preserve_legal_form_with_bare" {
        let normalized = normalize_legal_forms_with_bare(raw);
        return PreparedNormalizedView {
            value: normalized.normalized,
            reason_codes: normalized.steps,
            removed_tail: None,
        };
    }
    let normal = normalize_normality(raw);
    let policy = if operator.starts_with("legal_basename") {
        LegalSuffixProfile::CmbsTenantLabel
    } else {
        LegalSuffixProfile::RegabFirmIdentity
    };
    let legal = analyze_legal_suffixes(&normal.normalized, policy);
    let core = non_empty_or_fallback(&legal.basename, &normal.normalized);
    if operator.ends_with("_fingerprint") {
        let fingerprint = normalize_openrefine_fingerprint(&core);
        return PreparedNormalizedView {
            value: fingerprint.fingerprint.clone(),
            reason_codes: namekit_reason_codes(&fingerprint),
            removed_tail: None,
        };
    }
    if operator.ends_with("_tokens") {
        let tokens = tokenize_sorted_unique(&core);
        return PreparedNormalizedView {
            value: tokenized_value(&tokens),
            reason_codes: reason_codes(&normal, Some(&legal), Some(&tokens)),
            removed_tail: None,
        };
    }
    PreparedNormalizedView {
        value: core,
        reason_codes: reason_codes(&normal, Some(&legal), None),
        removed_tail: None,
    }
}

fn generic_normalized_views(raw: &str) -> BTreeMap<String, PreparedNormalizedView> {
    let normal = normalize_normality(raw);
    BTreeMap::from([(
        "core".to_string(),
        PreparedNormalizedView {
            value: normal.normalized.clone(),
            reason_codes: namekit_reason_codes(&normal),
            removed_tail: None,
        },
    )])
}

fn configured_normalized_views(
    profile: &EntityProfileDocument,
    mapping: &PrepareFieldMapping,
    observation: &PreparedInputObservation,
    patterns: &mut BTreeMap<String, regex::Regex>,
) -> Result<BTreeMap<String, PreparedNormalizedView>, Refusal> {
    let mut views = BTreeMap::new();
    for (view_name, field) in &mapping.normalized_view_fields {
        let Some(value) = prepared_context_string(observation, field).or_else(|| {
            (field == &observation.primary_surface.field)
                .then(|| observation.primary_surface.value.clone())
        }) else {
            continue;
        };
        // The canonical surface view is the surface's display text, not an
        // identifier: a placeholder-looking title ("N/A") is still the text
        // the row carries. Nulling it would leave the surface without its
        // surface-id view and refuse the whole run.
        let canonical = mapping.canonical_surface_normalized_view.as_deref() == Some(view_name);
        if !canonical && is_placeholder_value(&value, mapping) {
            continue;
        }
        let view = profile.normalized_views.get(view_name).ok_or_else(|| {
            EntityRefusalKind::Profile.to_refusal(
                "Prepare mapping references a normalized view that is not declared by the profile",
                json!({
                    "profile": profile.profile,
                    "view": view_name,
                    "field": field
                }),
                None,
            )
        })?;
        let legal = view
            .operators
            .first()
            .filter(|operator| {
                view.operators.len() == 1
                    && matches!(
                        operator.as_str(),
                        "legal_basename"
                            | "legal_basename_tokens"
                            | "legal_basename_fingerprint"
                            | "legal_name_preserved"
                            | "legal_name_preserved_tokens"
                            | "preserve_legal_form"
                            | "preserve_legal_form_with_bare"
                    )
            })
            .map(|operator| legal_normalized_view(&value, operator));
        let normalized = if let Some(normalized) = legal {
            normalized
        } else {
            apply_configured_normalizers_with_metadata(value.as_str(), view, patterns)?
        };
        let value = normalized.value.clone();
        if value.trim().is_empty() || (!canonical && is_placeholder_value(&value, mapping)) {
            continue;
        }

        let mut reason_codes = normalized.reason_codes;
        if reason_codes.is_empty() {
            reason_codes.push("configured_field_mapping".to_string());
        }
        if mapping
            .canonical_surface_normalized_view
            .as_deref()
            .is_some_and(|canonical| canonical == view_name)
        {
            reason_codes.push("surface_id_view".to_string());
        }
        views.insert(
            view_name.clone(),
            PreparedNormalizedView {
                value,
                reason_codes,
                removed_tail: normalized.removed_tail,
            },
        );
    }
    Ok(views)
}

fn prepared_context_string(observation: &PreparedInputObservation, field: &str) -> Option<String> {
    observation
        .context
        .get(field)
        .and_then(value_to_string)
        .or_else(|| observation.provenance.get(field).cloned())
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

pub(crate) fn apply_configured_normalizers_with_metadata(
    raw: &str,
    view: &crate::entity::profile::EntityNormalizedView,
    patterns: &mut BTreeMap<String, regex::Regex>,
) -> Result<PreparedNormalizedView, Refusal> {
    let mut normalized = PreparedNormalizedView {
        value: raw.to_string(),
        reason_codes: Vec::new(),
        removed_tail: None,
    };
    for operator in &view.operators {
        if let Some(name) = operator.strip_prefix("regex_replace:") {
            let spec = view.regex_replacements.get(name).ok_or_else(|| {
                EntityRefusalKind::Profile.to_refusal(
                    "Missing normalization regex replacement",
                    json!({"operator": operator}),
                    None,
                )
            })?;
            let pattern = match patterns.entry(spec.pattern.clone()) {
                std::collections::btree_map::Entry::Occupied(pattern) => pattern.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let compiled = regex::Regex::new(&spec.pattern).map_err(|error| {
                        EntityRefusalKind::Profile.to_refusal(
                            "Invalid normalization regex",
                            json!({"operator": operator, "error": error.to_string()}),
                            None,
                        )
                    })?;
                    slot.insert(compiled)
                }
            };
            if let std::borrow::Cow::Owned(replaced) =
                pattern.replace_all(&normalized.value, &spec.replacement)
            {
                normalized.value = replaced;
                normalized.reason_codes.push(operator.clone());
            }
            continue;
        }
        normalized.value = match operator.as_str() {
            "legal_basename"
            | "legal_basename_tokens"
            | "legal_basename_fingerprint"
            | "legal_name_preserved"
            | "legal_name_preserved_tokens"
            | "preserve_legal_form"
            | "preserve_legal_form_with_bare" => {
                let step = legal_normalized_view(&normalized.value, operator);
                normalized.reason_codes.extend(step.reason_codes);
                step.value
            }
            "strip_footnote_marks" => {
                let step = strip_footnote_marks(&normalized.value);
                if let Some(code) = step.step {
                    normalized.reason_codes.push(code);
                }
                step.normalized
            }
            "strip_security_tail" => {
                let step = strip_security_tail(&normalized.value);
                if let Some(code) = step.step {
                    normalized.reason_codes.push(code);
                    normalized.removed_tail = step.removed;
                }
                step.normalized
            }
            "fold_initialisms" => {
                if let Some(folded) = fold_initialisms(&normalized.value) {
                    normalized
                        .reason_codes
                        .push("initialisms_folded".to_string());
                    folded
                } else {
                    normalized.value.clone()
                }
            }
            "identity" => normalized.value.clone(),
            "ascii_trim_upper" => normalized.value.trim().to_ascii_uppercase(),
            "unicode_fold" => normalize_normality(&normalized.value).normalized,
            "lowercase" => normalized.value.to_lowercase(),
            "uppercase" => normalized.value.to_uppercase(),
            "normalize_whitespace" | "tokenize" => normalized
                .value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            "fingerprint" => normalize_openrefine_fingerprint(&normalized.value).fingerprint,
            "reverse_two_tokens" => {
                let tokens = normalized.value.split_whitespace().collect::<Vec<_>>();
                if let [first, second] = tokens.as_slice() {
                    format!("{second} {first}")
                } else {
                    String::new()
                }
            }
            // The comparable form of a person name; text that is not a person
            // name keeps its trimmed, case-folded spelling (nothing is guessed).
            "person_name" => crate::namekit::person::parse_person_name(&normalized.value)
                .map(|person| person.key())
                .unwrap_or_else(|| normalized.value.trim().to_lowercase()),
            // The primary name of a surface with a dba / fka marker, normalised;
            // a list or a plain name keeps its whole normalised spelling.
            "name_structure" => {
                let structure = crate::namekit::structure::parse_name_structure(&normalized.value);
                crate::namekit::structure::structure_key(&structure.primary).0
            }
            // A name with a trailing series number as its stem and number, so
            // `Fund III` and `Fund 3` share a value and `Fund II` does not; a
            // name without one keeps its trimmed, case-folded spelling.
            "fund_series" => crate::entity::session::party::fund_series(&normalized.value)
                .map(|series| series.key())
                .unwrap_or_else(|| normalized.value.trim().to_lowercase()),
            "placeholder_to_null" => {
                if is_common_placeholder_value(&normalized.value) {
                    String::new()
                } else {
                    normalized.value.clone()
                }
            }
            _ => {
                return Err(EntityRefusalKind::Profile.to_refusal(
                    "Prepare configured field mapping uses a normalization operator without a generic field-view implementation",
                    json!({ "operator": operator }),
                    None,
                ));
            }
        };
    }
    normalized.value = normalized.value.trim().to_string();
    Ok(normalized)
}

fn core_view_value(
    _profile_id: &str,
    views: &BTreeMap<String, PreparedNormalizedView>,
) -> Option<String> {
    marked_surface_id_view_name_from_views(views)
        .and_then(|view_name| views.get(&view_name).map(|view| view.value.clone()))
}

fn non_empty_or_fallback(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

fn tokenized_value(tokens: &NamekitTokenization) -> String {
    tokens
        .tokens
        .iter()
        .map(|token| token.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn reason_codes(
    normal: &NamekitNormalization,
    legal: Option<&LegalSuffixAnalysis>,
    tokens: Option<&NamekitTokenization>,
) -> Vec<String> {
    let mut codes = normal
        .reasons
        .iter()
        .map(|reason| reason.code.as_str().to_string())
        .collect::<BTreeSet<_>>();
    if let Some(legal) = legal {
        codes.extend(legal.reasons.iter().map(|reason| reason.code.to_string()));
    }
    if let Some(tokens) = tokens {
        codes.extend(
            tokens
                .reasons
                .iter()
                .map(|reason| reason.code.as_str().to_string()),
        );
    }
    codes.into_iter().collect()
}

fn namekit_reason_codes(normal: &NamekitNormalization) -> Vec<String> {
    normal
        .reason_codes()
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn validate_mapping(mapping: &PrepareFieldMapping) -> Result<(), Refusal> {
    if mapping.primary_surface_fields.is_empty() {
        return Err(EntityRefusalKind::Profile.to_refusal(
            "Prepare field mapping must declare at least one primary surface field",
            json!({ "field": "primary_surface_fields" }),
            None,
        ));
    }
    ensure_unique_non_empty("primary_surface_fields", &mapping.primary_surface_fields)?;
    ensure_unique_non_empty("context_fields", &mapping.context_fields)?;
    ensure_unique_non_empty("provenance_fields", &mapping.provenance_fields)?;
    ensure_unique_non_empty("placeholder_values", &mapping.placeholder_values)?;
    ensure_unique_non_empty("surface_key_fields", &mapping.surface_key_fields)?;
    ensure_unique_non_empty("nullable_fields", &mapping.nullable_fields)?;
    for name in &mapping.surface_key_fields {
        let declared = name == "core"
            || mapping.normalized_view_fields.contains_key(name)
            || mapping.context_fields.contains(name)
            || mapping.provenance_fields.contains(name);
        if !declared {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare surface key field must be a normalized view or a context/provenance field",
                json!({ "field": "surface_key_fields", "value": name }),
                None,
            ));
        }
    }
    if mapping
        .canonical_surface_normalized_view
        .as_ref()
        .is_some_and(|view| view.trim().is_empty())
    {
        return Err(EntityRefusalKind::Profile.to_refusal(
            "Prepare field mapping canonical normalized view must be non-empty",
            json!({ "field": "canonical_surface_normalized_view" }),
            None,
        ));
    }

    let mut anchor_namespaces = BTreeSet::new();
    let mut anchor_fields = BTreeSet::new();
    for (namespace, field) in &mapping.anchor_fields {
        if namespace.trim().is_empty() || field.trim().is_empty() {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare anchor mappings must use non-empty namespace and field names",
                json!({ "namespace": namespace, "field": field }),
                None,
            ));
        }
        if !anchor_namespaces.insert(namespace) || !anchor_fields.insert(field) {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare anchor mappings must not repeat namespaces or fields",
                json!({ "namespace": namespace, "field": field }),
                None,
            ));
        }
    }
    for (view_name, field) in &mapping.normalized_view_fields {
        if view_name.trim().is_empty() || field.trim().is_empty() {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare normalized view mappings must use non-empty view and field names",
                json!({ "view": view_name, "field": field }),
                None,
            ));
        }
    }
    if let Some(canonical_view) = mapping.canonical_surface_normalized_view.as_deref()
        && !mapping.normalized_view_fields.is_empty()
        && !mapping.normalized_view_fields.contains_key(canonical_view)
    {
        return Err(EntityRefusalKind::Profile.to_refusal(
            "Prepare canonical normalized view must be declared in normalized_view_fields",
            json!({
                "canonical_surface_normalized_view": canonical_view,
                "normalized_view_fields": mapping.normalized_view_fields.keys().collect::<Vec<_>>()
            }),
            None,
        ));
    }
    Ok(())
}

fn ensure_unique_non_empty(field: &str, values: &[String]) -> Result<(), Refusal> {
    let mut seen = BTreeSet::new();
    for value in values {
        if value.trim().is_empty() {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare field mapping contains an empty field name",
                json!({ "field": field }),
                None,
            ));
        }
        if !seen.insert(value.as_str()) {
            return Err(EntityRefusalKind::Profile.to_refusal(
                "Prepare field mapping contains duplicate field names",
                json!({ "field": field, "value": value }),
                None,
            ));
        }
    }
    Ok(())
}

fn is_placeholder_value(value: &str, mapping: &PrepareFieldMapping) -> bool {
    mapping
        .placeholder_values
        .iter()
        .any(|placeholder| value.trim().eq_ignore_ascii_case(placeholder.trim()))
        || is_common_placeholder_value(value)
}

fn is_common_placeholder_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_uppercase().as_str(),
        "" | "N/A" | "NA" | "NONE" | "NULL" | "UNKNOWN" | "000000000"
    )
}

fn validate_headers(headers: &[String], contract: &PrepareInputContract) -> Result<(), Refusal> {
    let header_set = headers.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for field in &contract.required_fields {
        if !header_set.contains(field.as_str()) {
            return Err(EntityRefusalKind::InputContract.to_refusal(
                "Prepare CSV input is missing a required profile field",
                json!({ "field": field, "available_fields": headers }),
                None,
            ));
        }
    }
    if !contract
        .mapping
        .primary_surface_fields
        .iter()
        .any(|field| header_set.contains(field.as_str()))
    {
        return Err(EntityRefusalKind::InputContract.to_refusal(
            "Prepare CSV input does not include any primary surface field",
            json!({
                "primary_surface_fields": contract.mapping.primary_surface_fields,
                "available_fields": headers
            }),
            None,
        ));
    }
    Ok(())
}

fn csv_row_to_raw(row_number: usize, headers: &[String], record: &StringRecord) -> PrepareRawRow {
    let values = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            (
                header.clone(),
                Value::String(record.get(index).unwrap_or_default().to_string()),
            )
        })
        .collect();
    PrepareRawRow { row_number, values }
}

fn json_object_to_raw(row_number: usize, object: &Map<String, Value>) -> PrepareRawRow {
    PrepareRawRow {
        row_number,
        values: object
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    }
}

fn primary_surface(
    row: &PrepareRawRow,
    contract: &PrepareInputContract,
) -> Result<PreparedSurface, Refusal> {
    for field in &contract.mapping.primary_surface_fields {
        let Some(value) = row.get(field) else {
            continue;
        };
        if let Some(surface) = scalar_string(value, row.row_number, field)? {
            return Ok(PreparedSurface {
                value: surface,
                field: field.clone(),
            });
        }
    }

    Err(EntityRefusalKind::InputContract.to_refusal(
        "No primary surface field produced a non-empty value",
        json!({
            "row_number": row.row_number,
            "primary_surface_fields": contract.mapping.primary_surface_fields
        }),
        None,
    ))
}

fn side_surfaces(
    row: &PrepareRawRow,
    field_name: Option<&str>,
) -> Result<Vec<PreparedSurface>, Refusal> {
    let Some(field_name) = field_name else {
        return Ok(Vec::new());
    };
    let Some(value) = row.get(field_name) else {
        return Ok(Vec::new());
    };
    let surfaces = decode_side_surfaces(value, row.row_number, field_name)?;
    Ok(surfaces
        .into_iter()
        .map(|value| PreparedSurface {
            value,
            field: field_name.to_string(),
        })
        .collect())
}

fn decode_side_surfaces(
    value: &Value,
    row_number: usize,
    field_name: &str,
) -> Result<Vec<String>, Refusal> {
    let items = match value {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items.clone(),
        Value::String(text) if text.trim().is_empty() => return Ok(Vec::new()),
        Value::String(text) => serde_json::from_str::<Value>(text.trim())
            .map_err(|error| {
                input_contract_refusal(
                    format!("Side field '{field_name}' must be valid JSON"),
                    row_number,
                    field_name,
                    Some(value),
                    Some(error.to_string()),
                )
            })?
            .as_array()
            .cloned()
            .ok_or_else(|| {
                input_contract_refusal(
                    format!("Side field '{field_name}' must decode to a JSON array"),
                    row_number,
                    field_name,
                    Some(value),
                    None,
                )
            })?,
        _ => {
            return Err(input_contract_refusal(
                format!("Side field '{field_name}' must be a JSON array of strings"),
                row_number,
                field_name,
                Some(value),
                None,
            ));
        }
    };

    let mut surfaces = Vec::new();
    for item in items {
        let text = item.as_str().ok_or_else(|| {
            input_contract_refusal(
                format!("Side field '{field_name}' may contain only strings"),
                row_number,
                field_name,
                Some(&item),
                None,
            )
        })?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(input_contract_refusal(
                format!("Side field '{field_name}' may not contain empty strings"),
                row_number,
                field_name,
                Some(&item),
                None,
            ));
        }
        surfaces.push(trimmed.to_string());
    }
    Ok(surfaces)
}

fn anchors(
    row: &PrepareRawRow,
    contract: &PrepareInputContract,
) -> Result<Vec<PreparedAnchor>, Refusal> {
    let mut anchors = Vec::new();
    for (namespace, field) in &contract.mapping.anchor_fields {
        let Some(value) = row.get(field) else {
            continue;
        };
        let Some(anchor_value) = scalar_string(value, row.row_number, field)? else {
            continue;
        };
        if is_placeholder_value(&anchor_value, &contract.mapping) {
            continue;
        }
        anchors.push(PreparedAnchor {
            namespace: namespace.clone(),
            value: anchor_value,
            field: field.clone(),
        });
    }
    Ok(anchors)
}

fn context(
    row: &PrepareRawRow,
    contract: &PrepareInputContract,
) -> Result<BTreeMap<String, Value>, Refusal> {
    let mut context = BTreeMap::new();
    // Primary surface fields are display text, never identifiers: a
    // placeholder-looking value must survive into the canonical view.
    let surface_fields = contract
        .mapping
        .primary_surface_fields
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    for field in context_field_names(&contract.mapping) {
        if field == "source_row_id" {
            continue;
        }
        let Some(value) = row.get(&field) else {
            continue;
        };
        if let Some(normalized) = normalized_context_value(value, row.row_number, &field)? {
            let keep = surface_fields.contains(field.as_str())
                || value_to_string(&normalized)
                    .is_none_or(|text| !is_placeholder_value(&text, &contract.mapping));
            if keep {
                context.insert(field, normalized);
            }
        }
    }
    Ok(context)
}

fn context_field_names(mapping: &PrepareFieldMapping) -> Vec<String> {
    mapping
        .context_fields
        .iter()
        .chain(mapping.normalized_view_fields.values())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn provenance(
    row: &PrepareRawRow,
    contract: &PrepareInputContract,
) -> Result<BTreeMap<String, String>, Refusal> {
    let mut provenance = BTreeMap::new();
    for field in &contract.mapping.provenance_fields {
        let Some(value) = row.get(field) else {
            continue;
        };
        if let Some(text) = scalar_string(value, row.row_number, field)? {
            provenance.insert(field.clone(), text);
        }
    }
    Ok(provenance)
}

fn scalar_string(value: &Value, row_number: usize, field: &str) -> Result<Option<String>, Refusal> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Value::Bool(value) => Ok(Some(value.to_string())),
        Value::Number(value) => Ok(Some(value.to_string())),
        _ => Err(input_contract_refusal(
            format!("Prepare field '{field}' must be scalar"),
            row_number,
            field,
            Some(value),
            None,
        )),
    }
}

fn normalized_context_value(
    value: &Value,
    row_number: usize,
    field: &str,
) -> Result<Option<Value>, Refusal> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Value::String(trimmed.to_string())))
            }
        }
        Value::Bool(_) | Value::Number(_) => Ok(Some(value.clone())),
        _ => Err(input_contract_refusal(
            format!("Prepare context field '{field}' must be scalar"),
            row_number,
            field,
            Some(value),
            None,
        )),
    }
}

fn blank_record(record: &StringRecord) -> bool {
    record.iter().all(|field| field.trim().is_empty())
}

enum PrepareInputFormat {
    Csv(u8),
    Jsonl,
}

fn prepare_input_format(path: &Path) -> Result<PrepareInputFormat, Refusal> {
    match path.extension().and_then(|extension| extension.to_str()) {
        Some("csv") => Ok(PrepareInputFormat::Csv(b',')),
        Some("tsv") => Ok(PrepareInputFormat::Csv(b'\t')),
        Some("jsonl" | "ndjson") => Ok(PrepareInputFormat::Jsonl),
        _ => Err(EntityRefusalKind::InputContract.to_refusal(
            "Prepare input must be CSV, TSV, JSONL, or NDJSON",
            json!({
                "path": path.display().to_string(),
                "supported_extensions": ["csv", "tsv", "jsonl", "ndjson"]
            }),
            None,
        )),
    }
}

fn entity_stream_format(format: &PrepareInputFormat) -> EntityStreamFormat {
    match format {
        PrepareInputFormat::Csv(_) => EntityStreamFormat::Csv,
        PrepareInputFormat::Jsonl => EntityStreamFormat::Jsonl,
    }
}

fn prepare_stream_provenance_samples(
    observations: &[PreparedInputObservation],
    chunks: &[EntityStreamChunkMetadata],
) -> Vec<EntityStreamRowProvenance> {
    observations
        .iter()
        .take(MAX_PREPARE_PROVENANCE_SAMPLES)
        .enumerate()
        .map(|(index, observation)| {
            let row_ordinal = observation
                .row_number
                .saturating_sub(1)
                .try_into()
                .unwrap_or_else(|_| u64::try_from(index).expect("sample index fits u64"));
            let chunk = chunks
                .iter()
                .find(|chunk| {
                    row_ordinal >= chunk.first_row_ordinal
                        && row_ordinal < chunk.row_end_exclusive()
                })
                .or_else(|| chunks.last());
            let source_row_id = observation.provenance.get("source_row_id").cloned();
            EntityStreamRowProvenance::new(
                EntityStreamStage::Prepare,
                chunk.map(|chunk| chunk.chunk_index).unwrap_or_default(),
                row_ordinal,
                source_row_id,
                chunk.map(|chunk| chunk.byte_start).unwrap_or_default(),
                0,
            )
        })
        .collect()
}

pub(crate) fn load_prepare_registry_snapshot(
    registry_dir: &Path,
) -> Result<PrepareRegistrySnapshot, Refusal> {
    let registry_json_path = registry_dir.join("registry.json");
    let registry_json_bytes = fs::read(&registry_json_path).map_err(|error| {
        EntityRefusalKind::RegistrySnapshot.to_refusal(
            "Failed to read entity registry snapshot metadata",
            json!({
                "registry": registry_dir.display().to_string(),
                "path": registry_json_path.display().to_string(),
                "error": error.to_string()
            }),
            None,
        )
    })?;
    let registry: RegistryJsonLite =
        serde_json::from_slice(&registry_json_bytes).map_err(|error| {
            EntityRefusalKind::RegistrySnapshot.to_refusal(
                "Failed to parse entity registry snapshot metadata",
                json!({
                    "registry": registry_dir.display().to_string(),
                    "path": registry_json_path.display().to_string(),
                    "error": error.to_string()
                }),
                None,
            )
        })?;

    Ok(PrepareRegistrySnapshot {
        id: registry.id,
        version: registry.version,
        source: registry_dir.display().to_string(),
        lookup_snapshot_hash: hash_registry_json_files(registry_dir)?,
    })
}

fn hash_registry_json_files(registry_dir: &Path) -> Result<String, Refusal> {
    let mut files = Vec::new();
    for entry in fs::read_dir(registry_dir).map_err(|error| {
        EntityRefusalKind::RegistrySnapshot.to_refusal(
            "Failed to read entity registry directory",
            json!({ "registry": registry_dir.display().to_string(), "error": error.to_string() }),
            None,
        )
    })? {
        let entry = entry.map_err(|error| {
            EntityRefusalKind::RegistrySnapshot.to_refusal(
                "Failed to inspect entity registry directory entry",
                json!({ "registry": registry_dir.display().to_string(), "error": error.to_string() }),
                None,
            )
        })?;
        let path = entry.path();
        if path.is_file()
            && path.extension().and_then(|extension| extension.to_str()) == Some("json")
        {
            files.push(path);
        }
    }
    files.sort();

    let mut hasher = blake3::Hasher::new();
    for path in files {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        hasher.update(name.as_bytes());
        hasher.update(&[0]);
        let bytes = fs::read(&path).map_err(|error| {
            EntityRefusalKind::RegistrySnapshot.to_refusal(
                "Failed to hash entity registry snapshot file",
                json!({ "path": path.display().to_string(), "error": error.to_string() }),
                None,
            )
        })?;
        hasher.update(&bytes);
        hasher.update(&[0]);
    }
    Ok(format!("blake3:{}", hasher.finalize().to_hex()))
}

fn prepare_summary(
    input_row_count: u64,
    observations: &[PreparedInputObservation],
    surfaces: &[PreparedSurfaceRecord],
    rejected_rows: &[PrepareRowRejection],
) -> BTreeMap<String, u64> {
    let rejected_row_numbers = rejected_rows
        .iter()
        .map(|rejection| rejection.row_number)
        .collect::<BTreeSet<_>>();
    let retained_observations = observations
        .iter()
        .filter(|observation| !rejected_row_numbers.contains(&observation.row_number))
        .collect::<Vec<_>>();
    let observation_count =
        u64::try_from(retained_observations.len()).expect("observation count fits u64");
    let surface_count = u64::try_from(surfaces.len()).expect("surface count fits u64");
    let raw_unique_surfaces = retained_observations
        .iter()
        .map(|observation| observation.primary_surface.value.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let mut summary = BTreeMap::from([
        ("row_count".to_string(), input_row_count),
        ("prepared_observations".to_string(), observation_count),
        (
            "raw_unique_surfaces".to_string(),
            u64::try_from(raw_unique_surfaces).expect("raw unique surface count fits u64"),
        ),
        ("prepared_surfaces".to_string(), surface_count),
        (
            "exact_resolved_surfaces".to_string(),
            u64::try_from(
                surfaces
                    .iter()
                    .filter(|surface| {
                        surface.exact_lookup.status == PreparedExactLookupStatus::Resolved
                    })
                    .count(),
            )
            .expect("exact resolved surface count fits u64"),
        ),
        (
            "unresolved_surfaces".to_string(),
            u64::try_from(
                surfaces
                    .iter()
                    .filter(|surface| {
                        surface.exact_lookup.status == PreparedExactLookupStatus::Unresolved
                    })
                    .count(),
            )
            .expect("unresolved surface count fits u64"),
        ),
        ("primary_surface_count".to_string(), observation_count),
        (
            "alias_surface_count".to_string(),
            retained_observations
                .iter()
                .map(|observation| {
                    u64::try_from(observation.alias_surfaces.len())
                        .expect("alias surface count fits u64")
                })
                .sum(),
        ),
        (
            "mention_surface_count".to_string(),
            retained_observations
                .iter()
                .map(|observation| {
                    u64::try_from(observation.mention_surfaces.len())
                        .expect("mention surface count fits u64")
                })
                .sum(),
        ),
        (
            "anchor_count".to_string(),
            retained_observations
                .iter()
                .map(|observation| {
                    u64::try_from(observation.anchors.len()).expect("anchor count fits u64")
                })
                .sum(),
        ),
    ]);
    if !rejected_rows.is_empty() {
        summary.insert(
            "rejected_row_count".to_string(),
            u64::try_from(rejected_rows.len()).expect("rejected row count fits u64"),
        );
    }
    summary
}

fn sort_rejections(rejections: &mut [PrepareRowRejection]) {
    rejections.sort_by(|left, right| {
        left.row_number
            .cmp(&right.row_number)
            .then_with(|| left.code.cmp(&right.code))
            .then_with(|| left.message.cmp(&right.message))
            .then_with(|| left.source_row_id.cmp(&right.source_row_id))
    });
}

fn write_surfaces_jsonl(path: &Path, surfaces: &[PreparedSurfaceRecord]) -> Result<(), Refusal> {
    let mut file = File::create(path).map_err(|error| {
        io_budget_refusal(
            "Failed to create prepare surfaces file",
            path,
            error.to_string(),
        )
    })?;
    for surface in surfaces {
        let line = serde_json::to_string(surface).map_err(|error| {
            EntityRefusalKind::ArtifactContract.to_refusal(
                "Failed to serialize prepare surface",
                json!({ "error": error.to_string() }),
                None,
            )
        })?;
        writeln!(file, "{line}").map_err(|error| {
            io_budget_refusal(
                "Failed to write prepare surfaces file",
                path,
                error.to_string(),
            )
        })?;
    }
    Ok(())
}

fn write_json_file<T: Serialize>(path: &Path, value: &T) -> Result<(), Refusal> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Failed to serialize prepare artifact",
            json!({ "error": error.to_string() }),
            None,
        )
    })?;
    fs::write(path, bytes).map_err(|error| {
        io_budget_refusal("Failed to write prepare artifact", path, error.to_string())
    })
}

fn hash_artifact_without_self(artifact: &PrepareRunArtifact) -> Result<String, Refusal> {
    let mut hashable = artifact.clone();
    hashable.artifact_content_hash.clear();
    hashable.metadata.artifact_content_hash.clear();
    let bytes = serde_json::to_vec(&hashable).map_err(|error| {
        EntityRefusalKind::ArtifactContract.to_refusal(
            "Failed to hash prepare artifact",
            json!({ "error": error.to_string() }),
            None,
        )
    })?;
    Ok(witness::hash_bytes(&bytes))
}

fn io_budget_refusal(message: &str, path: &Path, error: String) -> Refusal {
    EntityRefusalKind::IoBudget.to_refusal(
        message,
        json!({ "path": path.display().to_string(), "error": error }),
        None,
    )
}

fn input_contract_refusal(
    message: impl Into<String>,
    row_number: usize,
    field: &str,
    sample: Option<&Value>,
    error: Option<String>,
) -> Refusal {
    let mut detail = json!({
        "row_number": row_number,
        "field": field,
    });
    if let Some(sample) = sample {
        detail["sample"] = sample.clone();
    }
    if let Some(error) = error {
        detail["error"] = Value::String(error);
    }
    EntityRefusalKind::InputContract.to_refusal(message, detail, None)
}

fn prepare_row_rejection(
    row_number: usize,
    source_row_id: Option<String>,
    refusal: Refusal,
) -> PrepareRowRejection {
    let code = serde_json::to_value(&refusal.code)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "E_ENTITY_INPUT_CONTRACT".to_string());
    PrepareRowRejection {
        row_number,
        source_row_id,
        code,
        message: refusal.message,
        detail: Some(refusal.detail),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn cmbs_profile_and_contract() -> (EntityProfileDocument, PrepareInputContract) {
        let profile = EntityProfileDocument::from_yaml_str(
            crate::entity::profiles::builtin_source("cmbs_tenant_label")
                .expect("built-in CMBS profile"),
        )
        .expect("built-in CMBS profile parses");
        let contract = PrepareInputContract::for_builtin_profile(&profile)
            .expect("built-in CMBS prepare contract");
        (profile, contract)
    }

    fn csv_with_one_bad_surface(include_bad_row: bool) -> Vec<u8> {
        let mut csv = String::from(
            "source_row_id,deal_id,loan_id,property_id,raw_tenant_name,alias_surfaces_json,mention_surfaces_json\n",
        );
        csv.push_str("row-1,deal-1,loan-1,property-1,Sears,[],[]\n");
        if include_bad_row {
            csv.push_str("bad,deal-bad,loan-bad,property-bad,`,[],[]\n");
        }
        csv.push_str("row-3,deal-3,loan-3,property-3,Macy,[],[]\n");
        csv.into_bytes()
    }

    fn csv_with_one_bad_projection_row() -> Vec<u8> {
        let mut csv = String::from(
            "source_row_id,deal_id,loan_id,property_id,raw_tenant_name,alias_surfaces_json,mention_surfaces_json\n",
        );
        csv.push_str("row-1,deal-1,loan-1,property-1,Sears,[],[]\n");
        csv.push_str("bad,deal-bad,loan-bad,property-bad,Sears,not-json,[]\n");
        csv.push_str("row-3,deal-3,loan-3,property-3,Macy,[],[]\n");
        csv.into_bytes()
    }

    #[test]
    fn surface_preparation_rejects_unnormalisable_rows() {
        let (profile, contract) = cmbs_profile_and_contract();
        let projection = project_prepare_csv_reader_with_rejections(
            Cursor::new(csv_with_one_bad_surface(true)),
            b',',
            &contract,
            true,
        )
        .expect("unnormalisable surface still projects as an input observation");

        assert_eq!(projection.observations.len(), 3);
        assert!(projection.rejected_rows.is_empty());
        let output = prepare_surface_records_with_profile_and_rejections(
            Some(&profile),
            &contract.mapping,
            &projection.observations,
            true,
        )
        .expect("surface rejection is collected during preparation");

        assert_eq!(output.surfaces.len(), 2);
        assert_eq!(output.rejected_rows.len(), 1);
        assert_eq!(output.rejected_rows[0].row_number, 2);
        assert_eq!(
            output.rejected_rows[0].source_row_id.as_deref(),
            Some("bad")
        );
        assert_eq!(output.rejected_rows[0].code, "E_ENTITY_ARTIFACT_CONTRACT");
        assert!(
            output.rejected_rows[0]
                .message
                .contains("canonical normalized view")
        );
    }

    #[test]
    fn projection_refuses_structural_side_field_errors() {
        let (_profile, contract) = cmbs_profile_and_contract();
        let refusal = project_prepare_csv_reader_with_rejections(
            Cursor::new(csv_with_one_bad_projection_row()),
            b',',
            &contract,
            true,
        )
        .expect_err("structural side-field errors refuse the whole projection");

        assert_eq!(
            refusal.code,
            EntityRefusalKind::InputContract.refusal_code()
        );
        assert_eq!(refusal.detail["row_number"], 2);
        assert_eq!(refusal.detail["field"], "alias_surfaces_json");
        assert!(
            refusal
                .message
                .contains("Side field 'alias_surfaces_json' must be valid JSON")
        );
    }

    #[test]
    fn surface_ids_are_stable_when_a_row_is_rejected() {
        let (profile, contract) = cmbs_profile_and_contract();
        let clean = project_prepare_csv_reader_with_rejections(
            Cursor::new(csv_with_one_bad_surface(false)),
            b',',
            &contract,
            true,
        )
        .expect("clean projection");
        let with_rejection = project_prepare_csv_reader_with_rejections(
            Cursor::new(csv_with_one_bad_surface(true)),
            b',',
            &contract,
            true,
        )
        .expect("projection with one rejection");

        let clean_surfaces = prepare_surface_records_with_profile_and_rejections(
            Some(&profile),
            &contract.mapping,
            &clean.observations,
            true,
        )
        .expect("clean surfaces")
        .surfaces;
        let rejected_surfaces = prepare_surface_records_with_profile_and_rejections(
            Some(&profile),
            &contract.mapping,
            &with_rejection.observations,
            true,
        )
        .expect("surfaces after row rejection")
        .surfaces;

        let clean_ids = clean_surfaces
            .iter()
            .map(|surface| surface.surface_id.as_str())
            .collect::<Vec<_>>();
        let rejected_ids = rejected_surfaces
            .iter()
            .map(|surface| surface.surface_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(rejected_ids, clean_ids);
    }
}
