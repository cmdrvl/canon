//! Validate the final mapping, including aliases retained from earlier writes.
use crate::Refusal;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    version: String,
    dimensions: BTreeMap<String, Dimension>,
    projections: Vec<Projection>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dimension {
    #[serde(default)]
    ignored: BTreeSet<String>,
    #[serde(default)]
    unique: bool,
    #[serde(default)]
    disjoint: Vec<BTreeSet<String>>,
}

#[derive(Deserialize)]
struct Projection {
    rule_id: String,
    #[serde(default)]
    exclude: BTreeSet<String>,
    #[serde(flatten)]
    source: Source,
}

#[derive(Deserialize)]
#[serde(tag = "format", rename_all = "snake_case", deny_unknown_fields)]
enum Source {
    Structured {
        fields: BTreeMap<String, String>,
    },
    Delimited {
        delimiter: char,
        escape: char,
        widths: BTreeSet<usize>,
        slots: BTreeMap<String, usize>,
    },
}

fn invalid(message: &str) -> Value {
    json!({"code":"invalid_identity_policy","message":message})
}

fn parse(value: &Value) -> Result<Policy, Value> {
    let policy: Policy =
        serde_json::from_value(value.clone()).map_err(|e| invalid(&e.to_string()))?;
    if policy.version != "canon.registry.identity_policy.v1"
        || policy.projections.is_empty()
        || policy.dimensions.is_empty()
    {
        return Err(invalid(
            "A versioned policy needs dimensions and projections",
        ));
    }
    for (name, dim) in &policy.dimensions {
        let mut seen = BTreeSet::new();
        if name.trim().is_empty()
            || (!dim.unique && dim.disjoint.len() < 2)
            || dim.disjoint.iter().any(|group| {
                group.is_empty()
                    || group
                        .iter()
                        .any(|v| v.is_empty() || dim.ignored.contains(v) || !seen.insert(v))
            })
        {
            return Err(invalid("Invalid dimension or overlapping value groups"));
        }
    }
    let mut seen = BTreeSet::new();
    for projection in &policy.projections {
        let names = match &projection.source {
            Source::Structured { fields } => {
                if fields.values().any(|s| !s.starts_with('/') || s.len() < 2) {
                    return Err(invalid("Expected JSON pointers"));
                }
                fields.keys().collect::<Vec<_>>()
            }
            Source::Delimited {
                delimiter,
                escape,
                widths,
                slots,
            } => {
                if delimiter == escape
                    || widths.is_empty()
                    || widths
                        .iter()
                        .any(|w| *w == 0 || slots.values().any(|i| i >= w))
                {
                    return Err(invalid("Invalid delimiter, escape, slot or width"));
                }
                slots.keys().collect()
            }
        };
        if projection.rule_id.trim().is_empty()
            || !seen.insert(&projection.rule_id)
            || names.is_empty()
            || names.iter().any(|n| !policy.dimensions.contains_key(*n))
        {
            return Err(invalid("Duplicate rule or undeclared dimension"));
        }
    }
    Ok(policy)
}

fn split(input: &str, delimiter: char, escape: char) -> Option<Vec<String>> {
    let mut parts = vec![String::new()];
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch == delimiter {
            parts.push(String::new());
        } else {
            let ch = if ch == escape {
                let next = chars.next()?;
                if next != delimiter && next != escape {
                    return None;
                }
                next
            } else {
                ch
            };
            parts.last_mut()?.push(ch);
        }
    }
    Some(parts)
}

impl Projection {
    fn values<'a>(&'a self, row: &Value) -> Option<Vec<(&'a str, String)>> {
        let input = row["input"].as_str()?;
        if self.exclude.contains(input) {
            return Some(vec![]);
        }
        match &self.source {
            Source::Structured { fields } => fields
                .iter()
                .map(|(name, path)| Some((name.as_str(), row.pointer(path)?.as_str()?.to_owned())))
                .collect(),
            Source::Delimited {
                delimiter,
                escape,
                widths,
                slots,
            } => {
                let parts = split(input, *delimiter, *escape)?;
                if !widths.contains(&parts.len()) {
                    return None;
                }
                slots
                    .iter()
                    .map(|(name, index)| Some((name.as_str(), parts.get(*index)?.clone())))
                    .collect()
            }
        }
    }
}

fn read(path: &Path, proposed: &BTreeMap<PathBuf, Vec<u8>>) -> Result<Vec<u8>, Refusal> {
    if let Some(bytes) = proposed.get(path) {
        return Ok(bytes.clone());
    }
    fs::read(path).map_err(|e| super::add_entry::io_refusal(path, e))
}

type Groups = BTreeMap<String, BTreeMap<String, Value>>;

impl Policy {
    fn project(&self, row: &Value, location: &Value, groups: &mut Groups) -> Result<(), Value> {
        let Some(projection) = self
            .projections
            .iter()
            .find(|p| row["rule_id"] == p.rule_id)
        else {
            return Ok(());
        };
        let id = &row["canonical_id"];
        let projected = projection.values(row).ok_or_else(|| {
            json!({
                "code":"invalid_identity_row","canonical_id":id,"source":location
            })
        })?;
        for (name, value) in projected {
            let dimension = &self.dimensions[name];
            if dimension.ignored.contains(&value) {
                continue;
            }
            let group = dimension.disjoint.iter().position(|g| g.contains(&value));
            if value.trim().is_empty() || !dimension.unique && group.is_none() {
                return Err(
                    json!({"code":"invalid_identity_row","dimension":name,"canonical_id":id,"source":location}),
                );
            }
            let key = if dimension.unique {
                value.clone()
            } else {
                group.unwrap_or_default().to_string()
            };
            groups
                .entry(name.to_string())
                .or_default()
                .entry(key)
                .or_insert_with(|| json!({"value":value,"source":location}));
        }
        Ok(())
    }
}

/// Cache incumbent projections once per solve. Compare the entire proposed
/// component, including retained aliases that have no current observation.
pub(crate) struct SolverPolicy {
    policy: Policy,
    incumbents: BTreeMap<String, Groups>,
}

impl SolverPolicy {
    pub(crate) fn load(root: &Path) -> Result<Option<Self>, Refusal> {
        let path = root.join("registry.json");
        let metadata: Value = serde_json::from_slice(
            &fs::read(&path).map_err(|e| super::add_entry::io_refusal(&path, e))?,
        )
        .map_err(|e| Refusal::bad_registry(&root.display().to_string(), &e.to_string()))?;
        let Some(value) = metadata.get("identity_policy") else {
            return Ok(None);
        };
        let invalid =
            |reason: Value| Refusal::bad_registry(&root.display().to_string(), &reason.to_string());
        let policy = parse(value).map_err(invalid)?;
        let mut incumbents = BTreeMap::<String, Groups>::new();
        for item in fs::read_dir(root).map_err(|e| super::add_entry::io_refusal(root, e))? {
            let path = item
                .map_err(|e| super::add_entry::io_refusal(root, e))?
                .path();
            if !mapping_file(&path) || !path.is_file() {
                continue;
            }
            let rows: Vec<Value> = serde_json::from_slice(
                &fs::read(&path).map_err(|e| super::add_entry::io_refusal(&path, e))?,
            )
            .map_err(|e| Refusal::bad_registry(&path.display().to_string(), &e.to_string()))?;
            for (index, row) in rows.iter().enumerate() {
                let id = row["canonical_id"].as_str().unwrap_or_default();
                policy
                    .project(
                        row,
                        &json!({"path":path,"entry":index+1}),
                        incumbents.entry(id.into()).or_default(),
                    )
                    .map_err(invalid)?;
            }
        }
        Ok(Some(Self { policy, incumbents }))
    }

    pub(crate) fn conflict(
        &self,
        ids: &BTreeSet<String>,
        rows: impl Iterator<Item = Value>,
    ) -> Option<String> {
        let mut groups = Groups::new();
        for id in ids {
            if let Some(existing) = self.incumbents.get(id) {
                for (dimension, values) in existing {
                    groups
                        .entry(dimension.clone())
                        .or_default()
                        .extend(values.clone());
                }
            }
        }
        for row in rows {
            if self.policy.project(&row, &row, &mut groups).is_err() {
                return Some("invalid_identity_row".into());
            }
        }
        groups
            .iter()
            .find(|(_, values)| values.len() > 1)
            .map(|(dimension, _)| format!("slot_invariant_conflict:{dimension}"))
    }
}

fn mapping_file(path: &Path) -> bool {
    path.extension().and_then(|s| s.to_str()) == Some("json")
        && !matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("registry.json" | "_build.json")
        )
}

pub(crate) fn inspect(
    root: &Path,
    proposed: &BTreeMap<PathBuf, Vec<u8>>,
) -> Result<Vec<Value>, Refusal> {
    let metadata: Value = serde_json::from_slice(&read(&root.join("registry.json"), proposed)?)
        .map_err(|e| Refusal::bad_registry(&root.display().to_string(), &e.to_string()))?;
    let policy = match metadata.get("identity_policy") {
        None => None,
        Some(value) => match parse(value) {
            Ok(p) => Some(p),
            Err(reason) => return Ok(vec![reason]),
        },
    };
    let veto_path = root.join("_escrow/cannot_link.jsonl");
    if policy.is_none() && !veto_path.exists() && !proposed.contains_key(&veto_path) {
        return Ok(vec![]);
    }
    let mut findings = Vec::new();
    let owners = mapping_owners(root, proposed, policy.as_ref(), &mut findings)?;
    if veto_path.exists() || proposed.contains_key(&veto_path) {
        inspect_vetoes(&veto_path, proposed, &owners, &mut findings)?;
    }
    Ok(findings)
}

type Owners = BTreeMap<String, BTreeSet<String>>;

pub(crate) fn owners_for_key<'a>(owners: &'a Owners, key: &str) -> Option<&'a BTreeSet<String>> {
    if let Some(input) = key.strip_prefix("registry:alias:") {
        return owners.get(&format!("surface:{input}"));
    }
    owners.get(key.strip_prefix("registry:key:").unwrap_or(key))
}

pub(crate) fn incumbent_owners(root: &Path) -> Result<Owners, Refusal> {
    mapping_owners(root, &BTreeMap::new(), None, &mut Vec::new())
}

fn mapping_owners(
    root: &Path,
    proposed: &BTreeMap<PathBuf, Vec<u8>>,
    policy: Option<&Policy>,
    findings: &mut Vec<Value>,
) -> Result<Owners, Refusal> {
    let mut paths = fs::read_dir(root)
        .map_err(|e| super::add_entry::io_refusal(root, e))?
        .map(|e| e.map(|item| item.path()))
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|e| super::add_entry::io_refusal(root, e))?;
    paths.extend(proposed.keys().cloned());
    let mut owners = Owners::new();
    let mut redirects = BTreeMap::<String, BTreeSet<String>>::new();
    let mut values = BTreeMap::<String, Groups>::new();
    for path in paths {
        if path.parent() != Some(root)
            || !path.is_file() && !proposed.contains_key(&path)
            || !mapping_file(&path)
        {
            continue;
        }
        let rows: Vec<Value> = serde_json::from_slice(&read(&path, proposed)?)
            .map_err(|e| Refusal::bad_registry(&path.display().to_string(), &e.to_string()))?;
        for (index, row) in rows.iter().enumerate() {
            let (Some(id), Some(input), Some(rule)) = (
                row["canonical_id"].as_str(),
                row["input"].as_str(),
                row["rule_id"].as_str(),
            ) else {
                findings.push(json!({"code":"invalid_identity_row","path":path,"line":index+1}));
                continue;
            };
            let location = json!({"path":path,"entry":index+1,"rule_id":rule});
            let mut keys = vec![id.to_owned(), format!("registry:{id}")];
            if let Some(ns) = rule.strip_prefix("SESSION_KEY_") {
                keys.push(format!("{}:{input}", ns.to_ascii_lowercase()));
            } else if rule == super::correct::SUPERSEDED_ID_ALIAS {
                redirects
                    .entry(input.to_owned())
                    .or_default()
                    .insert(id.to_owned());
                keys.extend([input.to_owned(), format!("registry:{input}")]);
            } else {
                keys.push(format!("surface:{input}"));
            }
            for key in keys {
                owners.entry(key).or_default().insert(id.to_string());
            }
            let Some(policy) = policy else { continue };
            if let Err(reason) =
                policy.project(row, &location, values.entry(id.into()).or_default())
            {
                findings.push(reason);
            }
        }
    }
    for (id, dimensions) in values {
        for (dimension, groups) in dimensions {
            if groups.len() > 1 {
                findings.push(json!({"code":"slot_invariant_conflict","canonical_id":id,"dimension":dimension,"conflicts":groups.values().collect::<Vec<_>>()}));
            }
        }
    }
    for (alias, targets) in &redirects {
        let mut cursor = alias;
        let mut seen = BTreeSet::new();
        while let Some(next) = redirects.get(cursor) {
            if !seen.insert(cursor) || next.len() != 1 {
                findings.push(json!({"code":"ambiguous_identity_redirect","alias":alias}));
                break;
            }
            cursor = next.first().expect("one target");
        }
        if cursor != alias && targets.len() == 1 {
            for key in [alias.clone(), format!("registry:{alias}")] {
                owners.insert(key, BTreeSet::from([cursor.to_owned()]));
            }
        }
    }
    Ok(owners)
}

fn inspect_vetoes(
    veto_path: &Path,
    proposed: &BTreeMap<PathBuf, Vec<u8>>,
    owners: &Owners,
    findings: &mut Vec<Value>,
) -> Result<(), Refusal> {
    let bytes = read(veto_path, proposed)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| Refusal::bad_registry(&veto_path.display().to_string(), &e.to_string()))?;
    for (index, line) in text
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
    {
        let fact: Value = serde_json::from_str(line)
            .map_err(|e| Refusal::bad_registry(&veto_path.display().to_string(), &e.to_string()))?;
        let binding = |side: &str| {
            fact[side]
                .as_str()
                .and_then(|key| owners_for_key(owners, key))
        };
        if let (Some(left), Some(right)) = (binding("left_key"), binding("right_key")) {
            if left.len() != 1 || right.len() != 1 {
                findings.push(json!({"code":"ambiguous_cannot_link","path":veto_path,"line":index+1,"left_key":fact["left_key"],"right_key":fact["right_key"]}));
                continue;
            }
            for id in left.intersection(right) {
                findings.push(json!({"code":"cannot_link_violation","canonical_id":id,"path":veto_path,"line":index+1,"left_key":fact["left_key"],"right_key":fact["right_key"]}));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_with_memory(
    root: &Path,
    mut proposed: BTreeMap<PathBuf, Vec<u8>>,
    cannot_link: Option<&[u8]>,
) -> Result<(), Refusal> {
    if let Some(bytes) = cannot_link {
        proposed.insert(root.join("_escrow/cannot_link.jsonl"), bytes.to_vec());
    }
    validate(root, &proposed)
}

pub(crate) fn validate(root: &Path, proposed: &BTreeMap<PathBuf, Vec<u8>>) -> Result<(), Refusal> {
    let findings = inspect(root, proposed)?;
    if findings.is_empty() {
        return Ok(());
    }
    Err(super::add_entry::bad_registry_refusal(
        root,
        "Proposed identities violate registry constraints",
        json!({"reason":findings[0]["code"],"findings":findings,"writes_performed":false}),
        "Review the affected identities with canon registry correct",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projections_compare_retained_rows_across_formats_and_ignore_only_declared_sentinels() {
        let policy = parse(&json!({"version":"canon.registry.identity_policy.v1",
            "dimensions":{"kind":{"disjoint":[["A","a"],["B"]],"ignored":["?"]}},
            "projections":[
                {"format":"delimited","rule_id":"legacy","delimiter":"|","escape":"\\","widths":[2],"slots":{"kind":1}},
                {"format":"structured","rule_id":"new","fields":{"kind":"/attrs/tag"}}
            ]})).unwrap();
        let mut groups = Groups::new();
        for input in ["x\\|y|A", "x|?", "x|a"] {
            policy
                .project(
                    &json!({"input":input,"rule_id":"legacy"}),
                    &Value::Null,
                    &mut groups,
                )
                .unwrap();
        }
        assert_eq!(groups["kind"].len(), 1);
        for input in ["x|", "x|C", "x|A|a", "x|A\\", "x\\q|A"] {
            assert!(
                policy
                    .project(
                        &json!({"input":input,"rule_id":"legacy"}),
                        &Value::Null,
                        &mut groups
                    )
                    .is_err()
            );
        }
        let mut row = json!({"input":"anything","rule_id":"new"});
        assert!(policy.project(&row, &Value::Null, &mut groups).is_err());
        row["attrs"] = json!({"tag":"B"});
        policy.project(&row, &Value::Null, &mut groups).unwrap();
        assert_eq!(groups["kind"].len(), 2);
    }
}
