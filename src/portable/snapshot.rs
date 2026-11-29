#![forbid(unsafe_code)]

//! Exact lookup against a registry snapshot held in memory.
//!
//! A snapshot is the registry's lookup index written out as JSON by
//! `canon registry export --format lookup-snapshot`: every mapping entry in
//! index order. The rule that picks an entry for a value
//! ([`candidate_is_qualified`]) is the one `canon` lookup runs against the
//! SQLite index; both call this function.

use super::{PortableError, parse_request};
use crate::identity_scope::{
    CanonicalTypeRef, CoreIdentifierNamespaceClass, ExactLookupQualification,
    IdentifierNamespaceRef, IdentityScope, QualifiedIdentityRef, qualify_exact_lookup,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const SNAPSHOT_VERSION: &str = "canon.registry_lookup_snapshot.v1";
pub const LOOKUP_VERSION: &str = "canon.portable.lookup.v1";

const LEGACY_REGISTRY_CANONICAL_TYPE_DIGEST: &str =
    "blake3:42881f8ac1a32c3b2e04c1f1ec0fbf50a4529549819163e8326f9ebd96435370";

/// One mapping entry of a registry index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotEntry {
    pub input: String,
    pub canonical_id: String,
    pub canonical_type: String,
    pub rule_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<IdentifierNamespaceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<IdentityScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRegistry {
    pub id: String,
    pub version: String,
}

/// A registry's lookup index as one JSON document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub version: String,
    pub registry: SnapshotRegistry,
    /// True when a bare lookup of the registry is refused because an entry is
    /// scoped on a dimension the registry does not declare optional.
    pub scope_required: bool,
    /// In index order: mapping file name, then position in the file.
    pub entries: Vec<SnapshotEntry>,
    /// Superseded id to what a lookup reports for it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub successions: BTreeMap<String, Value>,
}

/// The scope and namespace a lookup is asked under. The default is a bare
/// lookup.
#[derive(Debug, Clone, Default)]
pub struct ExactLookupContext {
    pub namespace: Option<IdentifierNamespaceRef>,
    pub scope: Option<IdentityScope>,
}

/// An index entry that maps the looked-up value.
#[derive(Debug, Clone)]
pub struct CandidateEntry {
    pub canonical_id: String,
    pub canonical_type: String,
    pub rule_id: String,
    pub namespace: Option<IdentifierNamespaceRef>,
    pub scope: IdentityScope,
}

/// Whether `candidate` answers a lookup of `input_value` under `context`. The
/// error is the identity-scope message.
pub fn candidate_is_qualified(
    input_value: &str,
    candidate: &CandidateEntry,
    context: &ExactLookupContext,
) -> Result<bool, String> {
    let canonical_type = legacy_canonical_type_ref(&candidate.canonical_type);
    let candidate_namespace = candidate
        .namespace
        .clone()
        .unwrap_or_else(legacy_alias_namespace_ref);
    let query_namespace =
        query_namespace_for_context(context, &candidate_namespace, &candidate.scope);
    let query = QualifiedIdentityRef {
        version: String::new(),
        identifier_value: input_value.to_string(),
        canonical_type: canonical_type.clone(),
        namespace: query_namespace,
        scope: context.scope.clone().unwrap_or_default(),
    };
    let candidate = QualifiedIdentityRef {
        version: String::new(),
        identifier_value: input_value.to_string(),
        canonical_type,
        namespace: candidate_namespace,
        scope: candidate.scope.clone(),
    };

    Ok(matches!(
        qualify_exact_lookup(&query, &candidate).map_err(|error| {
            format!("Exact lookup qualification failed for input '{input_value}': {error}")
        })?,
        ExactLookupQualification::QualifiedMatch
    ))
}

fn query_namespace_for_context(
    context: &ExactLookupContext,
    candidate_namespace: &IdentifierNamespaceRef,
    candidate_scope: &IdentityScope,
) -> IdentifierNamespaceRef {
    if let Some(namespace) = &context.namespace {
        return namespace.clone();
    }
    if context.scope.is_some() || candidate_scope.dimensions.is_empty() {
        return candidate_namespace.clone();
    }
    legacy_alias_namespace_ref()
}

fn legacy_canonical_type_ref(canonical_type: &str) -> CanonicalTypeRef {
    CanonicalTypeRef::Extension {
        package_digest: LEGACY_REGISTRY_CANONICAL_TYPE_DIGEST.to_string(),
        vocabulary: "registry_mapping_canonical_type".to_string(),
        value: canonical_type.to_string(),
    }
}

fn legacy_alias_namespace_ref() -> IdentifierNamespaceRef {
    IdentifierNamespaceRef::Core {
        class: CoreIdentifierNamespaceClass::AliasSurface,
    }
}

/// Resolve values against a snapshot: a bare exact lookup, as
/// `canon <input> --registry <dir> --column <c> --emit json` runs it.
///
/// Request, either form:
/// * `{"values": ["Apex Capital LLC", ...]}`
/// * `{"rows": [{"name": "Apex Capital LLC"}, ...], "column": "name"}`
///
/// A value is trimmed and looked up exactly. A null, empty, missing or
/// non-scalar cell is counted under `null_value`, `empty_value`,
/// `missing_field` or `non_scalar_value`, one unresolved row per reason, as
/// the CLI reports them. The answer lists each distinct value once, sorted.
///
/// `mappings`, `unresolved` and `summary` carry the fields and values of the
/// CLI's `--emit json --plain-json-values` output. A request is JSON, so every
/// value is UTF-8 and the encoding fields always say `utf8`.
///
/// A request with no rows or values refuses with `empty_input`, the CLI's
/// `E_EMPTY_INPUT`. A snapshot with `scope_required` refuses with
/// `scope_required`: this API runs bare lookups only.
pub fn lookup_snapshot_json(
    request_json: &str,
    snapshot_json: &str,
) -> Result<String, PortableError> {
    let request = parse_request(request_json, "The request")?;
    let snapshot: RegistrySnapshot = serde_json::from_str(snapshot_json).map_err(|error| {
        PortableError::new(
            "invalid_snapshot",
            format!("The snapshot is not a {SNAPSHOT_VERSION} document: {error}"),
        )
    })?;
    if snapshot.version != SNAPSHOT_VERSION {
        return Err(PortableError::new(
            "invalid_snapshot",
            format!(
                "Snapshot version '{}' is not {SNAPSHOT_VERSION}",
                snapshot.version
            ),
        ));
    }
    if snapshot.scope_required {
        return Err(PortableError::new(
            "scope_required",
            "Registry contains scoped mapping entries; bare lookup requires an explicit scope",
        ));
    }
    let (values, special) = read_values(&request)?;
    if values.is_empty() && special.is_empty() {
        // The CLI's E_EMPTY_INPUT.
        return Err(PortableError::new(
            "empty_input",
            "Input has no processable rows",
        ));
    }

    let mut by_input = BTreeMap::<&str, Vec<&SnapshotEntry>>::new();
    for entry in &snapshot.entries {
        by_input
            .entry(entry.input.as_str())
            .or_default()
            .push(entry);
    }
    let context = ExactLookupContext::default();
    let mut mappings = Vec::new();
    let mut unresolved = Vec::new();
    for value in values.keys() {
        let mut found = None;
        for entry in by_input.get(value.as_str()).into_iter().flatten() {
            let candidate = CandidateEntry {
                canonical_id: entry.canonical_id.clone(),
                canonical_type: entry.canonical_type.clone(),
                rule_id: entry.rule_id.clone(),
                namespace: entry.namespace.clone(),
                scope: entry.scope.clone().unwrap_or_default(),
            };
            if candidate_is_qualified(value, &candidate, &context)
                .map_err(|message| PortableError::new("identity_scope", message))?
            {
                found = Some(candidate);
                break;
            }
        }
        match found {
            Some(candidate) => {
                let mut mapping = json!({
                    "input": value,
                    "input_encoding": "utf8",
                    "canonical_id": candidate.canonical_id,
                    "canonical_id_encoding": "utf8",
                    "canonical_type": candidate.canonical_type,
                    "rule_id": candidate.rule_id,
                    "confidence": "deterministic",
                });
                if let Some(succession) = snapshot.successions.get(&candidate.canonical_id) {
                    mapping["succession"] = succession.clone();
                }
                mappings.push(mapping);
            }
            None => unresolved.push(json!({
                "input": value,
                "input_encoding": "utf8",
                "reason": "no matching rule",
            })),
        }
    }
    for (reason, count) in &special {
        if *count > 0 {
            unresolved.push(json!({"input": null, "reason": reason}));
        }
    }
    let (resolved, missed) = (mappings.len(), unresolved.len());
    Ok(json!({
        "version": LOOKUP_VERSION,
        "registry": snapshot.registry,
        "summary": {"total": resolved + missed, "resolved": resolved, "unresolved": missed},
        "mappings": mappings,
        "unresolved": unresolved,
    })
    .to_string())
}

type Special = BTreeMap<&'static str, usize>;

/// The distinct trimmed values of a request and its unusable cells by reason.
fn read_values(request: &Value) -> Result<(BTreeMap<String, ()>, Special), PortableError> {
    let mut values = BTreeMap::new();
    let mut special = Special::new();
    let mut take = |cell: Option<&Value>| match cell {
        None => *special.entry("missing_field").or_insert(0) += 1,
        Some(Value::Null) => *special.entry("null_value").or_insert(0) += 1,
        Some(Value::Object(_) | Value::Array(_)) => {
            *special.entry("non_scalar_value").or_insert(0) += 1;
        }
        Some(scalar) => {
            let text = match scalar {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                *special.entry("empty_value").or_insert(0) += 1;
            } else {
                values.insert(trimmed.to_string(), ());
            }
        }
    };
    match (request.get("values"), request.get("rows")) {
        (Some(Value::Array(list)), None) => list.iter().for_each(|cell| take(Some(cell))),
        (None, Some(Value::Array(rows))) => {
            let column = request
                .get("column")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    PortableError::new("invalid_request", "A rows request needs a column name")
                })?;
            for (index, row) in rows.iter().enumerate() {
                let row = row.as_object().ok_or_else(|| {
                    PortableError::new(
                        "invalid_request",
                        format!("rows[{index}] is not a JSON object"),
                    )
                })?;
                take(row.get(column));
            }
        }
        _ => {
            return Err(PortableError::new(
                "invalid_request",
                "The request needs a values array, or a rows array with a column",
            ));
        }
    }
    Ok((values, special))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(entries: Value) -> String {
        json!({
            "version": SNAPSHOT_VERSION,
            "registry": {"id": "funds", "version": "1.0.0"},
            "scope_required": false,
            "entries": entries,
            "successions": {"FND-001": {"superseded_by": "FND-009", "chain": ["FND-009"],
                "succession": "merger", "effective_date": "2026-01-01"}},
        })
        .to_string()
    }

    fn entry(input: &str, id: &str) -> Value {
        json!({"input": input, "canonical_id": id, "canonical_type": "fund", "rule_id": "ALIAS"})
    }

    fn lookup(request: Value, snapshot: &str) -> Value {
        serde_json::from_str(&lookup_snapshot_json(&request.to_string(), snapshot).expect("ok"))
            .expect("JSON")
    }

    #[test]
    fn values_resolve_exactly_and_the_first_entry_in_index_order_wins() {
        let snap = snapshot(json!([
            entry("Apex Capital LLC", "FND-002"),
            entry("Apex Capital LLC", "FND-003"),
            entry("Old Apex", "FND-001"),
        ]));
        let out = lookup(
            json!({"values": [" Apex Capital LLC ", "apex capital llc", "Old Apex", "Apex Capital LLC"]}),
            &snap,
        );
        assert_eq!(
            out["summary"],
            json!({"total": 3, "resolved": 2, "unresolved": 1})
        );
        assert_eq!(out["mappings"][0]["canonical_id"], "FND-002");
        assert_eq!(out["mappings"][1]["succession"]["superseded_by"], "FND-009");
        assert!(out["mappings"][0].get("succession").is_none());
        assert_eq!(
            out["unresolved"],
            json!([{"input": "apex capital llc", "input_encoding": "utf8", "reason": "no matching rule"}])
        );
    }

    #[test]
    fn rows_count_unusable_cells_once_per_reason() {
        let snap = snapshot(json!([entry("7", "FND-007")]));
        let out = lookup(
            json!({"column": "name", "rows": [
                {"name": 7}, {"name": null}, {"name": null}, {"name": "  "},
                {"other": "x"}, {"name": ["a"]}
            ]}),
            &snap,
        );
        assert_eq!(out["mappings"][0]["canonical_id"], "FND-007");
        let reasons = out["unresolved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["reason"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            reasons,
            [
                "empty_value",
                "missing_field",
                "non_scalar_value",
                "null_value"
            ]
        );
        assert_eq!(out["summary"]["total"], 5);
    }

    #[test]
    fn a_scoped_snapshot_and_malformed_input_are_refused_by_code() {
        let scoped =
            snapshot(json!([])).replace("\"scope_required\":false", "\"scope_required\":true");
        let request = json!({"values": ["x"]}).to_string();
        assert_eq!(
            lookup_snapshot_json(&request, &scoped).unwrap_err().code,
            "scope_required"
        );
        let other = snapshot(json!([])).replace(SNAPSHOT_VERSION, "something.else");
        assert_eq!(
            lookup_snapshot_json(&request, &other).unwrap_err().code,
            "invalid_snapshot"
        );
        let good = snapshot(json!([]));
        assert_eq!(
            lookup_snapshot_json(r#"{"values":[]}"#, &good)
                .unwrap_err()
                .code,
            "empty_input"
        );
        assert_eq!(
            lookup_snapshot_json("{}", &good).unwrap_err().code,
            "invalid_request"
        );
        assert_eq!(
            lookup_snapshot_json(r#"{"rows":[1],"column":"a"}"#, &good)
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }
}
