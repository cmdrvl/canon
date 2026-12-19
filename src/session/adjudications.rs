//! Project reviewed decisions into the same evidence intake as JSONL.

use super::{
    SESSION_OBSERVATIONS_STREAM_ID, SessionJsonlInput, SessionJsonlSource,
    canonicalize_assertion_line, io_refusal, observation_artifact_refusal,
    open_current_stream_generation,
};
use crate::{Refusal, RefusalCode, witness::hash_bytes};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    schema_version: String,
    asserted_by: String,
    decisions: Vec<Decision>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    id: String,
    left: Selector,
    right: Selector,
    #[serde(rename = "type")]
    outcome: Outcome,
    #[serde(default)]
    relation: Option<String>,
    rationale: String,
    citations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selector {
    #[serde(default)]
    observation_id: Option<String>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    entity_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    AssertedAlias,
    Distinct,
    Related,
}

#[derive(Deserialize)]
struct Target {
    obs_id: String,
    entity_type: String,
    surface: String,
}

pub(super) fn refusal(path: &Path, message: impl Into<String>, details: Value) -> Refusal {
    Refusal {
        code: RefusalCode::EParse,
        message: message.into(),
        detail: json!({"path": path, "details": details, "writes_performed": false}),
        next_command: Some(
            "Correct the adjudications YAML and rerun session assert --adjudications".into(),
        ),
    }
}

pub(super) fn read(work: &Path, path: &Path, policy: &str) -> Result<SessionJsonlInput, Refusal> {
    let bytes = fs::read(path).map_err(|error| io_refusal(path, error))?;
    let document: Document = serde_yaml::from_slice(&bytes).map_err(|error| {
        refusal(
            path,
            format!("Invalid adjudications YAML: {error}"),
            Value::Null,
        )
    })?;
    if document.schema_version != "canon.session.adjudications.v1"
        || !document
            .asserted_by
            .strip_prefix("human:")
            .is_some_and(|name| !name.trim().is_empty())
        || document.decisions.is_empty()
    {
        return Err(refusal(
            path,
            "Adjudications require schema canon.session.adjudications.v1, a human reviewer and at least one decision",
            Value::Null,
        ));
    }
    let snapshot = open_current_stream_generation(work, SESSION_OBSERVATIONS_STREAM_ID)
        .map_err(|error| observation_artifact_refusal(&error.message))?;
    let mut targets = BTreeMap::new();
    for shard in snapshot
        .logical_paths()
        .filter(|name| name.starts_with("observations/") && name.ends_with(".jsonl"))
    {
        let bytes = snapshot
            .read_logical_file(shard)
            .ok_or_else(|| observation_artifact_refusal("observation shard is missing"))?;
        let text = std::str::from_utf8(bytes)
            .map_err(|error| observation_artifact_refusal(&error.to_string()))?;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let target: Target = serde_json::from_str(line)
                .map_err(|error| observation_artifact_refusal(&error.to_string()))?;
            targets.insert(target.obs_id.clone(), target);
        }
    }
    let mut by_surface = BTreeMap::<&str, Vec<&Target>>::new();
    for target in targets.values() {
        by_surface.entry(&target.surface).or_default().push(target);
    }
    let select = |selector: &Selector| {
        let valid_kind = |target: &&Target| {
            selector
                .entity_type
                .as_deref()
                .is_none_or(|kind| kind == target.entity_type)
        };
        match (&selector.observation_id, &selector.surface) {
            (Some(id), None) => targets.get(id).filter(valid_kind),
            (None, Some(surface)) => {
                let mut matches = by_surface
                    .get(surface.as_str())?
                    .iter()
                    .copied()
                    .filter(valid_kind);
                let target = matches.next()?;
                matches.next().is_none().then_some(target)
            }
            _ => None,
        }
    };
    let digest = hash_bytes(&bytes);
    let mut ids = BTreeSet::new();
    let mut input = String::new();
    for (index, decision) in document.decisions.into_iter().enumerate() {
        let error = |message| {
            refusal(
                path,
                message,
                json!({"decision": decision.id, "index": index}),
            )
        };
        if decision.id.trim().is_empty()
            || !ids.insert(decision.id.clone())
            || decision.rationale.trim().is_empty()
            || decision.citations.is_empty()
            || decision
                .citations
                .iter()
                .any(|citation| citation.trim().is_empty())
        {
            return Err(error(
                "Each adjudication needs a unique ID, rationale and citations",
            ));
        }
        let left = select(&decision.left)
            .ok_or_else(|| error("Left selector must identify exactly one observation"))?;
        let right = select(&decision.right)
            .ok_or_else(|| error("Right selector must identify exactly one observation"))?;
        let mut basis = json!({"rationale": decision.rationale, "citations": decision.citations});
        let kind = match (decision.outcome, decision.relation) {
            (Outcome::AssertedAlias, None) => "asserted_alias",
            (Outcome::Distinct, None) => {
                basis["authority"] = json!("reviewed");
                "distinct"
            }
            (Outcome::Related, Some(relation)) => {
                basis["relation"] = json!(relation);
                basis["subject"] = json!(left.obs_id);
                "related"
            }
            _ => return Err(error("Only related decisions require a relation field")),
        };
        if kind != "related" && left.entity_type != right.entity_type {
            return Err(error(
                "Alias and distinct decisions require endpoints of one entity type",
            ));
        }
        let line = json!({
            "type": kind, "left": left.obs_id, "right": right.obs_id, "basis": basis,
            "asserted_by": document.asserted_by,
            "source": {"channel": "adjudications", "id": digest,
                "locator": format!("adjudication:{}", decision.id), "content_hash": digest}
        })
        .to_string();
        canonicalize_assertion_line(&line, index + 1, policy).map_err(|rejected| {
            refusal(
                path,
                rejected.message,
                json!({"decision": decision.id, "fix": rejected.fix}),
            )
        })?;
        input.push_str(&line);
        input.push('\n');
    }
    Ok(SessionJsonlInput {
        path: path.to_path_buf(),
        label: "Adjudications",
        source: SessionJsonlSource::InMemory(input),
    })
}
