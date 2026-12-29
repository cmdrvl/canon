//! Bounded offline provider intake. The manifest binds raw sources and
//! ordered fact parts independently. A checkpoint never authorizes output.

use crate::distribution::cache::parse_digest;
use crate::fs_safety::{PlannedAccess, resolve_workspace_path};
use crate::provider_sdk::{
    FrozenSourceManifest, ProviderFactRecord, ProviderManifest, ProviderMaterializationDraft,
    ProviderMaterializationPackage, ProviderQuarantineRow, ProviderSdkError,
    ProviderSdkErrorCode as Code, ProviderSdkResult, SourceFormat, SourceRecordLocator,
    canonical_digest, finalize_manifest, finalize_source_manifest,
    finalize_verified_materialization, normalize_fact_record,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

pub const INPUT_VERSION: &str = "canon.provider.input.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub version: String,
    pub provider_manifest: ProviderManifest,
    pub source_manifest: FrozenSourceManifest,
    pub grain: String,
    pub scope: String,
    pub as_of: String,
    pub complete: bool,
    pub origin_ids: Vec<String>,
    pub profile_version: String,
    pub profile_blake3: String,
    pub package_bindings: Bindings,
    pub parts: Vec<Part>,
    /// A delta is a patch to a specific verified snapshot. Ordinary frozen
    /// packages remain complete snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<Delta>,
    #[serde(default)]
    pub pages: Vec<Page>,
    #[serde(default)]
    pub attempted_network_access: bool,
    #[serde(default)]
    pub used_source_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    pub previous: String,
    pub sequence: u64,
    pub deletion: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Bindings {
    pub ontology_package: String,
    pub identity_vocabulary_package: String,
    pub relationship_vocabulary_package: String,
    pub status_vocabulary_package: String,
    pub exception_vocabulary_package: String,
    pub identifier_namespace_package: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub path: String,
    pub bytes: usize,
    pub records: usize,
    pub content_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub source_path: String,
    pub request_sha256: String,
    pub response_sha256: String,
}

#[derive(Deserialize)]
struct Profile {
    version: String,
    grain: String,
    scope: String,
    as_of: String,
    package_bindings: Bindings,
    projection: Option<Projection>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Projection {
    pub namespace: String,
    pub match_field: String,
    pub surface_field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub input_digest: String,
    pub next_part: usize,
    pub records: usize,
    pub bytes: usize,
    pub quarantined: usize,
}

#[derive(Debug)]
pub struct VerifiedPackage {
    pub(crate) projection: Option<Projection>,
    pub(crate) manifest_digest: String,
    pub input: Input,
    pub package: ProviderMaterializationPackage,
    pub records: usize,
    pub bytes: usize,
    pub peak_buffered_records: usize,
}

#[derive(Debug)]
pub enum Outcome {
    Interrupted(Checkpoint),
    Complete(Box<VerifiedPackage>),
}

fn error(code: Code, message: &'static str) -> ProviderSdkError {
    ProviderSdkError::new(code, message)
}

fn digest(value: &str, algorithm: &str) -> ProviderSdkResult<()> {
    if !matches!(parse_digest(value), Ok((name,_)) if name == algorithm) {
        return Err(error(Code::ArtifactContract, "invalid digest declaration"));
    }
    Ok(())
}

pub(super) fn open(root: &Path, name: &str) -> ProviderSdkResult<File> {
    let path = resolve_workspace_path(root, "provider input", Path::new(name), PlannedAccess::Read)
        .map_err(|_| error(Code::ArtifactContract, "invalid input path"))?;
    if !path.exists {
        return Err(error(Code::MissingSourceFile, "declared input is missing"));
    }
    if path.leaf_is_symlink || path.relative_path.as_os_str() != name || name.contains('\\') {
        return Err(error(Code::ArtifactContract, "noncanonical input path"));
    }
    let file = File::open(path.canonical_path)
        .map_err(|_| error(Code::MissingSourceFile, "input unavailable"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(error(Code::ArtifactContract, "expected a regular file"));
    }
    Ok(file)
}

pub(super) fn bounded_bytes(path: &Path) -> ProviderSdkResult<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| error(Code::MissingSourceFile, "input unavailable"))?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| error(Code::MissingSourceFile, "input unreadable"))?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(error(Code::ResourceLimitExceeded, "input too large"));
    }
    Ok(bytes)
}

fn validate(input: &Input, profile: &[u8]) -> ProviderSdkResult<Option<Projection>> {
    if let Some(delta) = &input.delta {
        digest(&delta.previous, "blake3")?;
        if delta.sequence == 0 || delta.deletion != "explicit_tombstone" || !input.complete {
            return Err(error(Code::ArtifactContract, "invalid delta declaration"));
        }
    }
    if input.version != INPUT_VERSION
        || input.parts.is_empty()
        || input.origin_ids.is_empty()
        || input.origin_ids.iter().any(|id| id.trim().is_empty())
        || input.origin_ids.iter().collect::<BTreeSet<_>>().len() != input.origin_ids.len()
        || input.grain.trim().is_empty()
        || input.scope.trim().is_empty()
        || chrono::NaiveDate::parse_from_str(&input.as_of, "%Y-%m-%d").is_err()
    {
        return Err(error(
            Code::ArtifactContract,
            "invalid provider input declaration",
        ));
    }
    if input.attempted_network_access {
        return Err(error(
            Code::OfflinePolicy,
            "network acquisition is outside offline intake",
        ));
    }
    digest(&input.profile_blake3, "blake3")?;
    let profile_data: Profile = serde_yaml::from_slice(profile)
        .map_err(|_| error(Code::CompatibilityPolicy, "invalid profile"))?;
    if input.profile_blake3 != format!("blake3:{}", blake3::hash(profile))
        || profile_data.version != input.profile_version
        || profile_data.version.trim().is_empty()
        || profile_data.package_bindings != input.package_bindings
        || profile_data.scope != input.scope
        || profile_data.grain != input.grain
        || profile_data.as_of != input.as_of
        || input.provider_manifest.source_manifest_version != input.source_manifest.manifest_version
        || input.provider_manifest.parser.source_format != SourceFormat::JsonLinesUtf8
    {
        return Err(error(
            Code::CompatibilityPolicy,
            "incompatible profile or source manifest",
        ));
    }
    let b = &input.package_bindings;
    for binding in [
        &b.ontology_package,
        &b.identity_vocabulary_package,
        &b.relationship_vocabulary_package,
        &b.status_vocabulary_package,
        &b.exception_vocabulary_package,
        &b.identifier_namespace_package,
    ] {
        let (id, hash) = binding
            .split_once('@')
            .ok_or_else(|| error(Code::CompatibilityPolicy, "missing package pin"))?;
        if id.trim().is_empty() || digest(hash, "blake3").is_err() {
            return Err(error(Code::CompatibilityPolicy, "invalid package pin"));
        }
    }
    let mut paths = BTreeSet::new();
    let mut bytes = 0usize;
    for (name, size) in input
        .source_manifest
        .files
        .iter()
        .map(|f| (&f.path, f.bytes))
        .chain(input.parts.iter().map(|p| (&p.path, p.bytes)))
    {
        if !paths.insert(name) || size == 0 {
            return Err(error(Code::ArtifactContract, "empty or repeated part"));
        }
        bytes = bytes
            .checked_add(size)
            .ok_or_else(|| error(Code::ResourceLimitExceeded, "input size overflow"))?;
    }
    if bytes > input.provider_manifest.limits.max_input_bytes {
        return Err(error(
            Code::ResourceLimitExceeded,
            "cumulative input byte limit exceeded",
        ));
    }
    for part in &input.parts {
        digest(&part.content_digest, "blake3")?;
        if part.records == 0 {
            return Err(error(Code::ArtifactContract, "empty fact part"));
        }
    }
    let sources: BTreeSet<_> = input
        .source_manifest
        .files
        .iter()
        .map(|f| &f.path)
        .collect();
    if input
        .used_source_paths
        .iter()
        .any(|path| !sources.contains(path))
    {
        return Err(error(Code::UndeclaredFile, "undeclared source path"));
    }
    let mut pages = BTreeSet::new();
    for page in &input.pages {
        digest(&page.request_sha256, "sha256")?;
        digest(&page.response_sha256, "sha256")?;
        if !sources.contains(&page.source_path) || !pages.insert(&page.source_path) {
            return Err(error(
                Code::UndeclaredFile,
                "unknown or duplicate page source",
            ));
        }
    }
    Ok(profile_data.projection)
}

/// Each part is processed line by line. Hash the same bytes that are parsed,
/// including line endings. No records are returned before all checks pass.
fn scan(
    root: &Path,
    path: &str,
    size: usize,
    expected: &str,
    page: Option<&Page>,
    mut visit: impl FnMut(usize, &[u8]) -> ProviderSdkResult<()>,
) -> ProviderSdkResult<usize> {
    let file = open(root, path)?;
    if file.metadata().map(|m| m.len()).ok() != Some(size as u64) {
        return Err(error(Code::DigestMismatch, "input size changed"));
    }
    let mut reader = BufReader::new(file.take((size as u64).saturating_add(1)));
    let mut hash = blake3::Hasher::new();
    let mut sha = Sha256::new();
    let mut line = Vec::new();
    let mut count = 0;
    let mut bytes = 0;
    let mut failure = None;
    loop {
        line.clear();
        let n = reader
            .read_until(b'\n', &mut line)
            .map_err(|_| error(Code::MissingSourceFile, "input read failed"))?;
        if n == 0 {
            break;
        }
        bytes += n;
        hash.update(&line);
        if page.is_some() {
            sha.update(&line);
        }
        count += 1;
        if failure.is_none() {
            failure = visit(count, &line).err();
        }
    }
    if bytes != size
        || format!("blake3:{}", hash.finalize()) != expected
        || page.is_some_and(|p| p.response_sha256 != format!("sha256:{:x}", sha.finalize()))
    {
        return Err(error(Code::DigestMismatch, "input content changed"));
    }
    if let Some(failure) = failure {
        return Err(failure);
    }
    Ok(count)
}

fn verify_locators(
    root: &Path,
    input: &Input,
    facts: &[ProviderFactRecord],
    projection: Option<&Projection>,
    indexing: bool,
    mut cited_rows: Option<&mut BTreeMap<String, Value>>,
) -> ProviderSdkResult<()> {
    let mut locators = BTreeMap::<(&str, u64), Vec<&ProviderFactRecord>>::new();
    for fact in facts {
        locators
            .entry((&fact.locator.source_path, fact.locator.record_ordinal))
            .or_default()
            .push(fact);
    }
    let mut total = 0;
    for source in &input.source_manifest.files {
        let page = input
            .pages
            .iter()
            .find(|page| page.source_path == source.path);
        scan(
            root,
            &source.path,
            source.bytes,
            &source.content_digest,
            page,
            |ordinal, line| {
                total += 1;
                if total > input.provider_manifest.limits.max_rows {
                    return Err(error(
                        Code::ResourceLimitExceeded,
                        "source row limit exceeded",
                    ));
                }
                let Some(cited) = locators.remove(&(source.path.as_str(), ordinal as u64)) else {
                    return Ok(());
                };
                let row: Value = serde_json::from_slice(line)
                    .map_err(|_| error(Code::ArtifactContract, "invalid cited row"))?;
                for fact in cited {
                    if let Some(rows) = &mut cited_rows {
                        rows.insert(fact.fact_key.clone(), row.clone());
                    }
                    if (indexing || input.delta.is_some())
                        && (row["record_id"] != fact.fact_key
                            || fact.fields.get("record_id") != Some(&fact.fact_key)
                            || [
                                "operation",
                                "effective_from",
                                "effective_to",
                                "start_bound",
                                "end_bound",
                                "jurisdiction",
                            ]
                            .iter()
                            .any(|field| match row.get(*field) {
                                None => fact.fields.contains_key(*field),
                                Some(Value::String(value)) => {
                                    fact.fields.get(*field) != Some(value)
                                }
                                Some(_) => true,
                            }))
                    {
                        return Err(error(
                            Code::DigestMismatch,
                            "unbound indexed record or change",
                        ));
                    }
                    if let Some(mapping) = projection {
                        for field in [
                            mapping.match_field.as_str(),
                            mapping.surface_field.as_str(),
                            "as_of",
                            "identifier_namespace",
                            "veto",
                        ] {
                            if fact.fields.get(field).map(String::as_str)
                                != row.get(field).and_then(Value::as_str)
                            {
                                return Err(error(
                                    Code::DigestMismatch,
                                    "projection field differs from cited row",
                                ));
                            }
                        }
                    }
                    let field =
                        fact.locator.field_path.as_deref().ok_or_else(|| {
                            error(Code::ArtifactContract, "missing field locator")
                        })?;
                    let value = if field.starts_with('/') {
                        row.pointer(field)
                    } else {
                        row.get(field)
                    };
                    let source_value = value
                        .and_then(Value::as_str)
                        .ok_or_else(|| error(Code::ArtifactContract, "missing cited field"))?;
                    if projection.is_some()
                        && fact.fields.get("value").is_some_and(|v| v != source_value)
                        || fact.locator.line_number != ordinal as u64
                        || fact
                            .fields
                            .get("source_record_id")
                            .is_some_and(|id| row["record_id"] != id.as_str())
                        || !fact
                            .fields
                            .get(field)
                            .or_else(|| fact.fields.get("value"))
                            .is_some_and(|v| v == source_value)
                    {
                        return Err(error(
                            Code::DigestMismatch,
                            "record or field locator mismatch",
                        ));
                    }
                }
                Ok(())
            },
        )?;
    }
    if !locators.is_empty() {
        return Err(error(Code::ArtifactContract, "source ordinal out of range"));
    }
    Ok(())
}

/// Resume by verifying the prefix again. This keeps duplicate and limit
/// decisions independent of an untrusted checkpoint and avoids persisting rows.
pub fn read(
    manifest_path: &Path,
    profile_path: &Path,
    checkpoint: Option<&Checkpoint>,
    stop_after: Option<usize>,
) -> ProviderSdkResult<Outcome> {
    read_inner(
        manifest_path,
        profile_path,
        checkpoint,
        stop_after,
        false,
        None,
    )
}

pub(super) fn read_indexed(manifest: &Path, profile: &Path) -> ProviderSdkResult<Outcome> {
    read_inner(manifest, profile, None, None, true, None)
}

pub(super) fn read_cited(
    manifest: &Path,
    profile: &Path,
) -> ProviderSdkResult<(Box<VerifiedPackage>, BTreeMap<String, Value>)> {
    let mut rows = BTreeMap::new();
    let Outcome::Complete(package) =
        read_inner(manifest, profile, None, None, false, Some(&mut rows))?
    else {
        return Err(error(Code::CheckpointConflict, "incomplete cited input"));
    };
    Ok((package, rows))
}

fn read_inner(
    manifest_path: &Path,
    profile_path: &Path,
    checkpoint: Option<&Checkpoint>,
    stop_after: Option<usize>,
    indexing: bool,
    cited_rows: Option<&mut BTreeMap<String, Value>>,
) -> ProviderSdkResult<Outcome> {
    let raw = bounded_bytes(manifest_path)?;
    let mut input: Input = serde_json::from_slice(&raw)
        .map_err(|_| error(Code::ArtifactContract, "invalid input manifest"))?;
    input.provider_manifest = finalize_manifest(input.provider_manifest)?;
    input.source_manifest = finalize_source_manifest(input.source_manifest)?;
    let projection = validate(&input, &bounded_bytes(profile_path)?)?;
    let root = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let input_digest = canonical_digest(&input)?;
    if checkpoint.is_some_and(|c| {
        c.input_digest != input_digest || c.next_part == 0 || c.next_part >= input.parts.len()
    }) || stop_after.is_some_and(|n| n == 0 || checkpoint.is_some_and(|c| n <= c.next_part))
    {
        return Err(error(
            Code::CheckpointConflict,
            "checkpoint does not belong to this input",
        ));
    }
    let mut state = Checkpoint {
        input_digest,
        next_part: 0,
        records: 0,
        bytes: 0,
        quarantined: 0,
    };
    let mut facts = Vec::new();
    let mut quarantined_rows = Vec::new();
    let declared = input
        .source_manifest
        .files
        .iter()
        .map(|f| (f.path.clone(), f.content_digest.clone()))
        .collect();
    let limits = &input.provider_manifest.limits;
    for part in &input.parts {
        let rows = scan(
            root,
            &part.path,
            part.bytes,
            &part.content_digest,
            None,
            |ordinal, line| {
                state.records += 1;
                if state.records > limits.max_rows {
                    return Err(error(
                        Code::ResourceLimitExceeded,
                        "fact row limit exceeded",
                    ));
                }
                match serde_json::from_slice::<ProviderFactRecord>(line) {
                    Ok(fact) => {
                        if facts.len() >= limits.max_facts {
                            return Err(error(Code::ResourceLimitExceeded, "fact limit exceeded"));
                        }
                        let fact = normalize_fact_record(
                            fact,
                            &declared,
                            &input.provider_manifest.mapping.fact_schema,
                        )?;
                        facts.push(fact);
                    }
                    Err(_) => {
                        if quarantined_rows.len() >= limits.max_quarantine_rows {
                            return Err(error(
                                Code::ResourceLimitExceeded,
                                "quarantine limit exceeded",
                            ));
                        }
                        let raw_record_digest = format!("blake3:{}", blake3::hash(line));
                        quarantined_rows.push(ProviderQuarantineRow {
                            quarantine_key: format!("part:{}:{}", state.next_part, ordinal),
                            reason_code: "malformed_fact".to_owned(),
                            raw_record_digest,
                            source_digest: part.content_digest.clone(),
                            locator: SourceRecordLocator {
                                source_path: part.path.clone(),
                                record_ordinal: ordinal as u64,
                                line_number: ordinal as u64,
                                field_path: None,
                            },
                            message: "invalid fact row".into(),
                        });
                    }
                }
                Ok(())
            },
        )?;
        if rows != part.records {
            return Err(error(Code::ArtifactContract, "part record count mismatch"));
        }
        state.next_part += 1;
        state.bytes += part.bytes;
        state.quarantined = quarantined_rows.len();
        if checkpoint.is_some_and(|c| c.next_part == state.next_part && c != &state) {
            return Err(error(Code::CheckpointConflict, "checkpoint counts changed"));
        }
        if stop_after == Some(state.next_part) && state.next_part < input.parts.len() {
            return Ok(Outcome::Interrupted(state));
        }
    }
    verify_locators(
        root,
        &input,
        &facts,
        projection.as_ref(),
        indexing,
        cited_rows,
    )?;
    let package = finalize_verified_materialization(
        &input.provider_manifest,
        &input.source_manifest,
        ProviderMaterializationDraft {
            used_source_paths: input.used_source_paths.clone(),
            attempted_network_access: false,
            facts,
            quarantined_rows: Vec::new(),
            diagnostics: Vec::new(),
            checkpoint: None,
        },
        quarantined_rows,
    )?;
    let bytes = state.bytes
        + input
            .source_manifest
            .files
            .iter()
            .map(|f| f.bytes)
            .sum::<usize>();
    Ok(Outcome::Complete(Box::new(VerifiedPackage {
        projection,
        manifest_digest: format!("blake3:{}", blake3::hash(&raw)),
        input,
        package,
        records: state.records,
        bytes,
        peak_buffered_records: state.records,
    })))
}
