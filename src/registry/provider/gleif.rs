//! Offline LEI interpretation. Identity, consolidation and succession are
//! separate claims and use the original row and field as their citations.
use super::{
    ProviderOption, ProviderSchema, frozen,
    index::{Reader, Release, Selector, Snapshot},
    projection::{self, Report},
};
mod api;
use crate::{
    keys::{KeyNamespace, is_placeholder},
    provider_sdk::{
        ProviderFactRecord, ProviderSdkError, ProviderSdkErrorCode as Code, ProviderSdkResult,
        SourceRecordLocator, canonical_digest,
    },
    temporal::relation::{IntervalBoundary, TimeInterval, parse_valid_time},
    witness::hash_bytes,
};
pub(super) use api::capture;
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

pub(super) const SNAPSHOT_VERSION: &str = "canon.gleif.snapshot.v1";
pub(super) const PROFILE_VERSION: &str = "canon.gleif.match_profile.v1";
const FACT_SCHEMA: &str = "canon.gleif.fact.v1";
const MAX_SHARD: u64 = 128 * 1024 * 1024;
const MAX_ROWS: usize = 100_000;
const MAX_FANOUT: usize = 100;

pub(super) fn schema() -> ProviderSchema {
    let mut schema = ProviderSchema {
        id:"gleif".into(),name:"GLEIF".into(),
        description:"LEI identity, accounting consolidation and reporting exceptions from a local snapshot or explicit API capture".into(),
        seed_columns:vec!["lei".into(),"legal_name".into(),"fulltext".into()],id_types:vec!["lei".into()],
        id_type_inference:BTreeMap::from([("lei".into(),"lei".into())]),
        options:vec![ProviderOption {
            key:"snapshot".into(),value_type:"string".into(),required:false,secret:false,
            description:"Required with --cache, the SQLite index from registry provider-index. Use --input-manifest alone for a frozen cut.".into(),
            enum_values:vec![],env_fallback:None,default:None,example:None,
        }],
        mutual_exclusions:vec![],interval_encoding:Some("validity [start,end) unless explicitly bounded".into()),
        examples:vec![],
    };
    api::options(&mut schema);
    schema
}

fn invalid(message: &'static str) -> ProviderSdkError {
    ProviderSdkError::new(Code::ArtifactContract, message)
}

fn lei(raw: &str) -> ProviderSdkResult<String> {
    KeyNamespace::Lei
        .canonicalise(raw)
        .map_err(|_| invalid("invalid LEI"))
}

fn timestamp(value: &str) -> ProviderSdkResult<String> {
    if NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
        return Ok(format!("{value}T00:00:00Z"));
    }
    DateTime::parse_from_rfc3339(value)
        .map(|d| {
            d.with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        })
        .map_err(|_| invalid("invalid GLEIF timestamp"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: String,
    grain: String,
    scope: String,
    as_of: String,
    #[serde(default)]
    jurisdictions: BTreeSet<String>,
    #[serde(default)]
    package_bindings: Option<frozen::Bindings>,
    #[serde(default)]
    projection: Option<frozen::Projection>,
}

fn profile(path: &Path) -> ProviderSdkResult<(Profile, String)> {
    let bytes = frozen::bounded_bytes(path)?;
    let policy: Profile =
        serde_yaml::from_slice(&bytes).map_err(|_| invalid("invalid GLEIF profile"))?;
    if policy.version != PROFILE_VERSION
        || policy.grain != "organisation"
        || policy.scope.trim().is_empty()
        || NaiveDate::parse_from_str(&policy.as_of, "%Y-%m-%d").is_err()
        || policy.jurisdictions.iter().any(|s| s.trim().is_empty())
        || policy.projection.as_ref().is_some_and(|p| {
            p.namespace != "lei" || p.match_field != "lei" || p.surface_field != "legal_name"
        })
    {
        return Err(invalid("incompatible GLEIF profile"));
    }
    Ok((policy, hash_bytes(&bytes)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Local {
    version: String,
    scope: String,
    as_of: String,
    profile_blake3: String,
    origin_ids: BTreeSet<String>,
    golden_copy_dir: Option<String>,
    level1: Option<Vec<String>>,
    level2: Option<Vec<String>>,
    exceptions: Option<Vec<String>>,
    files: BTreeMap<String, String>,
    #[serde(default)]
    capture: Option<api::Receipt>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Entity,
    Relationship,
    Exception,
}

impl Family {
    fn field(self) -> &'static str {
        match self {
            Self::Entity | Self::Exception => "lei",
            Self::Relationship => "start_node_id",
        }
    }
}

struct Row {
    family: Family,
    data: Value,
    locator: SourceRecordLocator,
    digest: String,
}

impl Row {
    fn text<'a>(&'a self, fields: &[&str]) -> Option<&'a str> {
        fields.iter().find_map(|field| {
            self.data
                .get(field)
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
        })
    }

    fn required<'a>(&'a self, fields: &[&str]) -> ProviderSdkResult<&'a str> {
        self.text(fields)
            .ok_or_else(|| invalid("missing GLEIF source field"))
    }

    fn source(&self, field: &str) -> Value {
        if let Some(wire) = self.data.get("_wire") {
            let mut source = wire.clone();
            let pointer = wire["pointer"].as_str().unwrap_or_default();
            let suffix = match field {
                "lei" => "lei".into(),
                "legal_name" => "entity/legalName/name".into(),
                "entity_status" => "entity/status".into(),
                "jurisdiction" => "entity/legalJurisdiction".into(),
                "registration_status" => "registration/status".into(),
                "recorded_at" => "registration/lastUpdateDate".into(),
                "start_node_id" => "relationship/startNode/id".into(),
                "end_node_id" => "relationship/endNode/id".into(),
                "relationship_type" => "relationship/type".into(),
                "relationship_status" => "relationship/status".into(),
                "exception_category" => "category".into(),
                "exception_reason1" => "reason".into(),
                _ if field.starts_with("period_") => {
                    let (index, part) = field[7..]
                        .split_once('_')
                        .expect("normalized relationship period");
                    let index = index.parse::<usize>().expect("normalized period index") - 1;
                    let part = match part {
                        "start_date" => "startDate",
                        "end_date" => "endDate",
                        _ => "type",
                    };
                    format!("relationship/periods/{index}/{part}")
                }
                _ if field.starts_with("/successors/") => {
                    if let Some(path) = wire["event_sources"][field].as_str() {
                        path.to_owned()
                    } else if self.data["successors"]
                        .as_array()
                        .is_some_and(|v| v.len() == 1)
                        && wire["singular_successor"] == true
                    {
                        field.replacen("/successors/0", "entity/successorEntity", 1)
                    } else {
                        field.replacen("/successors/", "entity/successorEntities/", 1)
                    }
                }
                _ => field
                    .trim_start_matches('/')
                    .replace("other_names/", "entity/otherNames/"),
            };
            source["field_path"] = json!(format!("{pointer}/attributes/{suffix}"));
            return source;
        }
        json!({"source_path":self.locator.source_path,"source_digest":self.digest,
            "record_ordinal":self.locator.record_ordinal,"line_number":self.locator.line_number,
            "field_path":field})
    }

    fn cite(&self, fields: &[&str]) -> Value {
        fields
            .iter()
            .find(|field| self.data.get(**field).is_some())
            .map_or(Value::Null, |field| self.source(field))
    }

    fn record(
        &self,
        key: &str,
        name: &str,
        family: &str,
        detail: &Value,
    ) -> ProviderSdkResult<ProviderFactRecord> {
        let mut locator = self.locator.clone();
        let fields = match self.family {
            Family::Relationship => CHILD,
            Family::Entity => LEI,
            Family::Exception => &["lei", "LEI", "LEIRegistration.LEI"],
        };
        locator.field_path = fields
            .iter()
            .find(|field| self.data.get(**field).is_some())
            .map(|field| {
                self.source(field)["field_path"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            });
        let fields = BTreeMap::from([
            ("value".into(), key.into()),
            ("identifier_namespace".into(), "lei".into()),
            ("name".into(), name.into()),
            ("family".into(), family.into()),
            ("detail".into(), detail.to_string()),
        ]);
        Ok(ProviderFactRecord {
            fact_key: canonical_digest(&(&self.digest, &locator, family, name, detail))?,
            fact_schema: FACT_SCHEMA.into(),
            fields,
            source_digest: self.digest.clone(),
            locator,
        })
    }
}

fn shard(
    root: &Path,
    path: &str,
    digest: &str,
    family: Family,
    rows: &mut Vec<Row>,
) -> ProviderSdkResult<()> {
    let mut bytes = Vec::new();
    frozen::open(root, path)?
        .take(MAX_SHARD + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("unreadable GLEIF shard"))?;
    if bytes.len() as u64 > MAX_SHARD || hash_bytes(&bytes) != digest {
        return Err(ProviderSdkError::new(
            Code::DigestMismatch,
            "GLEIF shard pin or limit violated",
        ));
    }
    let mut push = |data: Value, ordinal: usize, line: u64| -> ProviderSdkResult<()> {
        if !data.is_object() || rows.len() >= MAX_ROWS {
            return Err(invalid("invalid GLEIF row or cohort limit exceeded"));
        }
        rows.push(Row {
            family,
            data,
            locator: SourceRecordLocator {
                source_path: path.to_owned(),
                record_ordinal: ordinal as u64 + 1,
                line_number: line,
                field_path: None,
            },
            digest: digest.to_owned(),
        });
        Ok(())
    };
    if path.ends_with(".csv") {
        let mut csv = csv::Reader::from_reader(bytes.as_slice());
        let header = csv
            .headers()
            .map_err(|_| invalid("invalid GLEIF CSV header"))?
            .clone();
        if header.iter().collect::<BTreeSet<_>>().len() != header.len() {
            return Err(invalid("duplicate GLEIF CSV column"));
        }
        let has = |fields: &[&str]| header.iter().any(|field| fields.contains(&field));
        let supported = match family {
            Family::Entity => {
                has(LEI)
                    && has(NAME)
                    && has(&["entity_status", "Entity.EntityStatus"])
                    && has(&["registration_status", "Registration.RegistrationStatus"])
            }
            Family::Relationship => {
                has(CHILD)
                    && has(PARENT)
                    && has(&["relationship_type", "Relationship.RelationshipType"])
                    && has(&["relationship_status", "Relationship.RelationshipStatus"])
            }
            Family::Exception => {
                has(&["lei", "LEI", "LEIRegistration.LEI"])
                    && has(&["exception_category", "ExceptionCategory"])
            }
        };
        if !supported {
            return Err(invalid("missing GLEIF CSV columns"));
        }
        for (i, record) in csv.records().enumerate() {
            let record = record.map_err(|_| invalid("invalid GLEIF CSV"))?;
            let line = record.position().map_or(i as u64 + 2, |p| p.line());
            let data = header
                .iter()
                .zip(&record)
                .map(|(key, v)| (key.to_owned(), json!(v)))
                .collect();
            push(Value::Object(data), i, line)?;
        }
    } else if path.ends_with(".jsonl") {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Err(invalid("empty GLEIF JSONL shard"));
        }
        for (i, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
            if line.is_empty() {
                continue;
            }
            push(
                serde_json::from_slice(line).map_err(|_| invalid("invalid GLEIF JSONL"))?,
                i,
                i as u64 + 1,
            )?;
        }
    } else if path.ends_with(".json") {
        let items: Vec<Value> =
            serde_json::from_slice(&bytes).map_err(|_| invalid("expected GLEIF JSON array"))?;
        for (i, item) in items.into_iter().enumerate() {
            push(item, i, 1)?;
        }
    } else {
        return Err(invalid("unknown GLEIF shard encoding"));
    }
    Ok(())
}

fn valid_period(row: &Row) -> Option<TimeInterval> {
    let start = row.text(&["valid_from", "effective_from", "effective_date"])?;
    let end = row.text(&["valid_to", "effective_to"]);
    interval(row, start, end)
}

fn interval(row: &Row, start: &str, end: Option<&str>) -> Option<TimeInterval> {
    let mut interval = json!({"start_at":timestamp(start).ok()?,"start_bound":row.text(&["start_bound"]).unwrap_or("inclusive")});
    if let Some(end) = end {
        interval["end_at"] = json!(timestamp(end).ok()?);
        interval["end_bound"] = json!(row.text(&["end_bound"]).unwrap_or("exclusive"));
    }
    parse_valid_time(&interval).ok()
}

fn relationship_period(row: &Row) -> Option<(TimeInterval, Value, Value)> {
    let mut candidates = Vec::new();
    if let Some(period) = valid_period(row) {
        candidates.push((
            period,
            row.cite(&["valid_from", "effective_from", "effective_date"]),
            row.cite(&["valid_to", "effective_to"]),
        ));
    }
    // Golden Copy may list accounting and document periods alongside the
    // relationship. Only the typed relationship period supports an edge.
    for field in row.data.as_object()?.keys() {
        let (start, end) = if let Some(prefix) = field.strip_suffix(".periodType") {
            if !prefix.starts_with("Relationship.RelationshipPeriods.RelationshipPeriod.") {
                continue;
            }
            (format!("{prefix}.startDate"), format!("{prefix}.endDate"))
        } else if let Some(prefix) = field.strip_suffix("_type") {
            if !prefix.starts_with("period") {
                continue;
            }
            (format!("{prefix}_start_date"), format!("{prefix}_end_date"))
        } else {
            continue;
        };
        if row.data[field] != "RELATIONSHIP_PERIOD" {
            continue;
        }
        let period = interval(row, row.text(&[&start])?, row.text(&[&end]))?;
        candidates.push((period, row.cite(&[&start]), row.cite(&[&end])));
    }
    if candidates.len() != 1 {
        return None;
    }
    candidates.pop()
}

fn contains(period: &TimeInterval, at: &str) -> bool {
    period
        .start_at
        .as_deref()
        .is_none_or(|v| v < at || (v == at && period.start_bound == IntervalBoundary::Inclusive))
        && period
            .end_at
            .as_deref()
            .is_none_or(|v| v > at || (v == at && period.end_bound == IntervalBoundary::Inclusive))
}

const LEI: &[&str] = &["lei", "LEI"];
const NAME: &[&str] = &["legal_name", "Entity.LegalName"];
const CHILD: &[&str] = &["start_node_id", "Relationship.StartNode.NodeID"];
const PARENT: &[&str] = &["end_node_id", "Relationship.EndNode.NodeID"];
const RECORDED: &[&str] = &[
    "recorded_at",
    "Registration.LastUpdateDate",
    "last_update_date",
];

fn entity(
    row: &Row,
    policy: &Profile,
    facts: &mut Vec<ProviderFactRecord>,
) -> ProviderSdkResult<()> {
    let id = lei(row.required(LEI)?)?;
    let name = row.required(NAME)?.trim();
    if is_placeholder(name) {
        return Err(invalid("invalid legal name"));
    }
    let status = row.required(&["entity_status", "Entity.EntityStatus"])?;
    let registration = row.required(&["registration_status", "Registration.RegistrationStatus"])?;
    let jurisdiction = row.text(&[
        "jurisdiction",
        "legal_jurisdiction",
        "Entity.LegalJurisdiction",
    ]);
    let recorded = row.text(RECORDED).map(timestamp).transpose()?;
    let period = valid_period(row);
    let day = format!("{}T00:00:00Z", policy.as_of);
    let reason = if row.text(&["veto"]) == Some("true") {
        Some("vetoed")
    } else if !policy.jurisdictions.is_empty()
        && jurisdiction.is_none_or(|s| !policy.jurisdictions.contains(s))
    {
        Some("jurisdiction_mismatch")
    } else if recorded.as_ref().is_some_and(|at| at > &day) {
        Some("future_recording")
    } else if status == "INACTIVE" {
        Some("inactive_entity")
    } else if status != "ACTIVE" {
        Some("unknown_entity_status")
    } else if registration != "ISSUED" {
        Some("registration_status")
    } else if period
        .as_ref()
        .is_some_and(|period| !contains(period, &day))
    {
        Some("outside_validity")
    } else if row
        .text(&[
            "valid_from",
            "effective_from",
            "effective_date",
            "valid_to",
            "effective_to",
        ])
        .is_some()
        && period.is_none()
    {
        Some("invalid_period")
    } else {
        None
    };
    let mut detail = json!({"lei":id,"legal_name":name,"entity_status":status,"registration_status":registration,
        "jurisdiction":jurisdiction,"recorded_at":recorded,"valid_time":period,"reason":reason,
        "lei_source":row.cite(LEI),"name_source":row.cite(NAME),"recorded_source":row.cite(RECORDED),
        "entity_status_source":row.cite(&["entity_status","Entity.EntityStatus"]),
        "registration_status_source":row.cite(&["registration_status","Registration.RegistrationStatus"]),
        "jurisdiction_source":row.cite(&["jurisdiction","legal_jurisdiction","Entity.LegalJurisdiction"])});
    let mut aliases = BTreeMap::new();
    for field in ["other_names", "former_names"] {
        if let Some(values) = row.data.get(field) {
            let list = values
                .as_array()
                .ok_or_else(|| invalid("invalid GLEIF name list"))?;
            for (i, item) in list.iter().enumerate() {
                let text = item
                    .as_str()
                    .or_else(|| item["name"].as_str())
                    .ok_or_else(|| invalid("invalid GLEIF name"))?;
                aliases.insert(
                    format!("/{field}/{i}"),
                    (text.trim().to_owned(), field.to_owned(), item.clone()),
                );
            }
        }
    }
    for (field, value) in row.data.as_object().expect("object").iter() {
        if field.starts_with("Entity.OtherEntityNames.OtherEntityName.")
            && field
                .rsplit('.')
                .next()
                .is_some_and(|s| s.parse::<u32>().is_ok())
            && let Some(name) = value.as_str().filter(|s| !s.trim().is_empty())
        {
            let kind = row
                .data
                .get(format!("{field}.type"))
                .and_then(Value::as_str)
                .unwrap_or("other_names");
            aliases.insert(
                field.clone(),
                (name.trim().to_owned(), kind.into(), value.clone()),
            );
        }
    }
    let mut names = Vec::new();
    for (path, (spelling, kind, raw)) in aliases {
        if spelling.is_empty() || is_placeholder(&spelling) {
            continue;
        }
        let alias =
            json!({"lei":id,"name":spelling,"kind":kind,"raw":raw,"source":row.source(&path)});
        names.push(alias.clone());
        facts.push(row.record(&id, &spelling, "alternate", &alias)?);
    }
    detail["names"] = json!(names);
    let mut successors = BTreeMap::new();
    let mut unresolved = Vec::new();
    if let Some(values) = row.data.get("successors") {
        for (i, item) in values
            .as_array()
            .ok_or_else(|| invalid("invalid successor list"))?
            .iter()
            .enumerate()
        {
            let Some(target) = item.as_str().or_else(|| item["lei"].as_str()) else {
                let name = item["name"]
                    .as_str()
                    .ok_or_else(|| invalid("invalid successor"))?;
                unresolved.push(json!({"name":name,"reason":"missing_lei","source":row.source(&format!("/successors/{i}/name"))}));
                continue;
            };
            successors.insert(format!("/successors/{i}"), (lei(target)?, item.clone()));
        }
    }
    for (field, value) in row.data.as_object().expect("object").iter() {
        if field.starts_with("successor_name_")
            && let Some(name) = value.as_str().filter(|v| !v.trim().is_empty())
        {
            let key = field.replace("successor_name_", "successor_lei_");
            if row.text(&[&key]).is_none() {
                unresolved
                    .push(json!({"name":name,"reason":"missing_lei","source":row.source(field)}));
            }
        }
        if (field.starts_with("successor_lei_")
            || (field.starts_with("Entity.SuccessorEntities.SuccessorEntity.")
                && field.ends_with(".SuccessorLEI")))
            && let Some(target) = value.as_str().filter(|s| !s.trim().is_empty())
        {
            // A bare successor has no dated event binding. Preserve the
            // reference without assigning an unrelated entity event.
            successors.insert(field.clone(), (lei(target)?, json!({"lei":target})));
        }
    }
    if !unresolved.is_empty() {
        detail["unresolved_successors"] = json!(unresolved);
    }
    facts.push(row.record(&id, name, "identity", &detail)?);
    for (pointer, (target, raw)) in successors {
        let edge = Row {
            family: Family::Entity,
            data: raw,
            locator: row.locator.clone(),
            digest: row.digest.clone(),
        };
        let valid = valid_period(&edge);
        let recorded = edge.text(RECORDED).map(timestamp).transpose()?;
        let date_source = |keys: &[&str]| {
            keys.iter()
                .find(|field| edge.data.get(**field).is_some())
                .map_or(Value::Null, |key| row.source(&format!("{pointer}/{key}")))
        };
        let detail = json!({"subject":target,"object":id,"relation":"successor_of","valid_time":valid,
            "recorded_at":recorded,"source":row.source(&pointer),"raw":edge.data,
            "subject_source":row.source(&pointer),"object_source":row.cite(LEI),
            "start_source":date_source(&["valid_from","effective_from","effective_date"]),
            "end_source":date_source(&["valid_to","effective_to"]),
            "recorded_source":date_source(RECORDED),
            "reason":if target==id {Some("self_link")} else if valid.is_none() {Some("missing_period")}
                else if recorded.is_none() {Some("missing_recording")}
                else if recorded.as_ref().is_some_and(|r|r>&day) {Some("future_recording")}
                else if valid.as_ref().is_some_and(|v|!contains(v,&day)) {Some("outside_validity")} else {None}});
        facts.push(row.record(&id, &target, "successor", &detail)?);
    }
    Ok(())
}

fn relation(row: &Row, policy: &Profile) -> ProviderSdkResult<ProviderFactRecord> {
    let child = lei(row.required(CHILD)?)?;
    let parent = lei(row.required(PARENT)?)?;
    let role = row.required(&["relationship_type", "Relationship.RelationshipType"])?;
    let relation = match role {
        "IS_DIRECTLY_CONSOLIDATED_BY" => "parent_of",
        "IS_ULTIMATELY_CONSOLIDATED_BY" => "ultimate_parent_of",
        _ => "unsupported",
    };
    let status = row.required(&["relationship_status", "Relationship.RelationshipStatus"])?;
    let recorded = row.text(RECORDED).map(timestamp).transpose()?;
    let period = relationship_period(row);
    let day = format!("{}T00:00:00Z", policy.as_of);
    let reason = if child == parent {
        Some("self_link")
    } else if relation == "unsupported" {
        Some("unsupported_role")
    } else if status != "ACTIVE"
        || row.text(&["veto"]) == Some("true")
        || row
            .text(&["registration_status", "Registration.RegistrationStatus"])
            .is_some_and(|s| s != "PUBLISHED" && s != "ISSUED")
        || [
            "start_node_type",
            "end_node_type",
            "start_node_id_type",
            "end_node_id_type",
            "Relationship.StartNode.NodeIDType",
            "Relationship.EndNode.NodeIDType",
        ]
        .iter()
        .any(|field| row.text(&[field]).is_some_and(|kind| kind != "LEI"))
    {
        Some("inactive_relationship")
    } else if recorded.as_ref().is_some_and(|at| at > &day) {
        Some("future_recording")
    } else if period.is_none() {
        Some("missing_period")
    } else if period.as_ref().is_some_and(|(v, _, _)| !contains(v, &day)) {
        Some("outside_validity")
    } else {
        None
    };
    let (period, start_source, end_source) = period.map_or(
        (None, Value::Null, Value::Null),
        |(interval, start, end)| (Some(interval), start, end),
    );
    let detail = json!({"relation":relation,"subject":parent,"object":child,"relationship_type":role,
        "relationship_status":status,"recorded_at":recorded,"valid_time":period,"reason":reason,
        "source":row.cite(&["relationship_type","Relationship.RelationshipType"]),
        "child_source":row.cite(CHILD),"parent_source":row.cite(PARENT),
        "start_source":start_source,"end_source":end_source,
        "recorded_source":row.cite(RECORDED)});
    row.record(&child, &parent, "relationship", &detail)
}

fn exception(row: &Row) -> ProviderSdkResult<ProviderFactRecord> {
    let child = lei(row.required(&["lei", "LEI", "LEIRegistration.LEI"])?)?;
    let kind = row.required(&["exception_category", "ExceptionCategory"])?;
    let mut reasons = Vec::new();
    for (field, value) in row.data.as_object().expect("object") {
        if (field.starts_with("exception_reason") || field.starts_with("ExceptionReason"))
            && !value.is_null()
            && value != ""
        {
            reasons.push(json!({"value":value,"source":row.source(field)}));
        }
    }
    let detail = json!({"lei":child,"category":kind,"reasons":reasons,"source":row.cite(&["exception_category","ExceptionCategory"]),
        "lei_source":row.cite(&["lei","LEI","LEIRegistration.LEI"])});
    row.record(&child, kind, "exception", &detail)
}

fn materialize(rows: Vec<Row>, policy: &Profile) -> ProviderSdkResult<Vec<ProviderFactRecord>> {
    let mut facts = Vec::new();
    let mut surfaces = BTreeMap::<String, BTreeSet<String>>::new();
    let mut ids = BTreeSet::new();
    for row in &rows {
        if row
            .data
            .get("veto")
            .is_some_and(|v| !matches!(v.as_str(), Some("true" | "false")))
        {
            return Err(invalid("invalid GLEIF veto"));
        }
        if row.data.get("operation").is_some_and(|v| v != "upsert")
            || row.text(&["DeletedAt", "deleted_at"]).is_some()
        {
            return Err(invalid("deleted GLEIF row in full snapshot"));
        }
        match row.family {
            Family::Entity => {
                if !ids.insert(lei(row.required(LEI)?)?) {
                    return Err(invalid("duplicate LEI entity"));
                }
                entity(row, policy, &mut facts)?;
            }
            Family::Relationship => facts.push(relation(row, policy)?),
            Family::Exception => facts.push(exception(row)?),
        }
    }
    if ids.is_empty() {
        return Err(invalid("empty GLEIF identity cut"));
    }
    for fact in &facts {
        if matches!(fact.fields["family"].as_str(), "identity" | "alternate") {
            surfaces
                .entry(fact.fields["name"].clone())
                .or_default()
                .insert(fact.fields["value"].clone());
        }
    }
    for fact in &mut facts {
        if fact.fields["family"] == "identity" && surfaces[&fact.fields["name"]].len() > 1 {
            fact.fields.insert("ambiguous_name".into(), "true".into());
        }
    }
    facts.sort_by(|a, b| a.fact_key.cmp(&b.fact_key));
    if facts
        .windows(2)
        .any(|pair| pair[0].fact_key == pair[1].fact_key)
    {
        return Err(invalid("duplicate GLEIF fact"));
    }
    Ok(facts)
}

pub(super) fn local_release(
    manifest: &Path,
    raw: &[u8],
    profile_path: &Path,
) -> ProviderSdkResult<Release> {
    let local: Local =
        serde_json::from_slice(raw).map_err(|_| invalid("invalid GLEIF snapshot"))?;
    let (policy, profile_digest) = profile(profile_path)?;
    if let Some(receipt) = &local.capture {
        api::verify(manifest, raw, receipt)
            .map_err(|_| invalid("invalid GLEIF capture receipt"))?;
    }
    if local.version != SNAPSHOT_VERSION
        || local.scope != policy.scope
        || local.as_of != policy.as_of
        || local.profile_blake3 != profile_digest
        || local.origin_ids.is_empty()
        || local.origin_ids.iter().any(|s| s.trim().is_empty())
    {
        return Err(invalid("incompatible GLEIF snapshot"));
    }
    let paths = match (
        local.golden_copy_dir,
        local.level1,
        local.level2,
        local.exceptions,
    ) {
        (Some(dir), None, None, None) => [
            vec![format!("{dir}/lei2.csv")],
            vec![format!("{dir}/rr.csv")],
            vec![format!("{dir}/re.csv")],
        ],
        (None, Some(a), Some(b), Some(c)) if !a.is_empty() && !b.is_empty() && !c.is_empty() => {
            [a, b, c]
        }
        _ => return Err(invalid("declare all three GLEIF families")),
    };
    let root = manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut rows = Vec::new();
    let mut used = BTreeSet::new();
    for (family, files) in [Family::Entity, Family::Relationship, Family::Exception]
        .into_iter()
        .zip(paths)
    {
        for path in files {
            let digest = local
                .files
                .get(&path)
                .ok_or_else(|| invalid("unpinned GLEIF file"))?;
            if !used.insert(path.clone()) {
                return Err(invalid("duplicate GLEIF file"));
            }
            shard(root, &path, digest, family, &mut rows)?;
        }
    }
    if used.iter().ne(local.files.keys()) {
        return Err(invalid("extra GLEIF source file"));
    }
    let count = rows.len();
    for row in &mut rows {
        if local.capture.is_some() {
            let source = &row.data["_wire"];
            row.digest = source["source_digest"]
                .as_str()
                .ok_or_else(|| invalid("missing capture digest"))?
                .to_owned();
            row.locator.source_path = source["source_path"]
                .as_str()
                .ok_or_else(|| invalid("missing capture path"))?
                .to_owned();
            row.locator.record_ordinal = source["record_ordinal"]
                .as_u64()
                .ok_or_else(|| invalid("missing capture ordinal"))?;
        } else if row.data.get("_wire").is_some() {
            return Err(invalid("unverified GLEIF capture locator"));
        }
    }
    let facts = if rows.is_empty() && local.capture.is_some() {
        Vec::new()
    } else {
        materialize(rows, &policy)?
    };
    let manifest_digest = hash_bytes(raw);
    let lineage = canonical_digest(
        &json!({"version":local.version,"scope":local.scope,"origins":local.origin_ids,"bindings":policy.package_bindings}),
    )?;
    Ok(Release {
        result: Snapshot {
            source: "gleif".into(),
            revision: manifest_digest.clone(),
            scope: local.scope,
            as_of: local.as_of,
            profile_digest,
            namespace: "lei".into(),
            candidate_field: "name".into(),
            origin_ids: local.origin_ids.into_iter().collect(),
            peak_buffered_records: count,
            ..Snapshot::default()
        },
        lineage,
        manifest_digest,
        content_digest: canonical_digest(&facts)?,
        delta: None,
        parts: local
            .files
            .into_iter()
            .map(|(path, content_digest)| frozen::Part {
                path,
                content_digest,
                bytes: 0,
                records: 0,
            })
            .collect(),
        facts,
    })
}

pub(super) fn portable_release(manifest: &Path, path: &Path) -> ProviderSdkResult<Release> {
    let (policy, profile_digest) = profile(path)?;
    let (package, mut raw) = frozen::read_cited(manifest, path)?;
    let input = &package.input;
    if input.profile_version != PROFILE_VERSION
        || input.profile_blake3 != profile_digest
        || !input.complete
        || input.delta.is_some()
        || !input.pages.is_empty()
        || policy.projection.is_none()
        || input.provider_manifest.mapping.fact_schema != FACT_SCHEMA
        || !package.package.quarantined_rows.is_empty()
        || package.package.facts.len() > MAX_ROWS
    {
        return Err(invalid("incomplete GLEIF input"));
    }
    let mut rows = Vec::new();
    for fact in &package.package.facts {
        let data = raw
            .remove(&fact.fact_key)
            .ok_or_else(|| invalid("missing GLEIF citation"))?;
        if data.get("_wire").is_some() {
            return Err(invalid("unverified GLEIF capture locator"));
        }
        let family = match data["source_role"].as_str() {
            Some("entity") => Family::Entity,
            Some("relationship") => Family::Relationship,
            Some("exception") => Family::Exception,
            _ => return Err(invalid("unknown GLEIF record family")),
        };
        let field = family.field();
        if data["as_of"] != policy.as_of
            || data["identifier_namespace"] != "lei"
            || fact.fields.get("identifier_namespace").map(String::as_str) != Some("lei")
            || !matches!(data["veto"].as_str(), Some("true" | "false"))
            || fact.fields.get("veto").map(String::as_str) != data["veto"].as_str()
            || fact.fields.get("as_of") != Some(&policy.as_of)
            || data.get("operation").is_some_and(|v| v != "upsert")
            || fact.fields.get("operation").is_some_and(|v| v != "upsert")
            || fact
                .locator
                .field_path
                .as_deref()
                .is_none_or(|p| p.strip_prefix('/').unwrap_or(p) != field)
            || fact.fields.get("value").map(String::as_str) != data[field].as_str()
        {
            return Err(invalid("inconsistent GLEIF citation"));
        }
        rows.push(Row {
            family,
            data,
            locator: fact.locator.clone(),
            digest: fact.source_digest.clone(),
        });
    }
    let facts = materialize(rows, &policy)?;
    let lineage = canonical_digest(
        &json!({"source":input.source_manifest.source_id,"scope":input.scope,"origins":input.origin_ids,"bindings":input.package_bindings}),
    )?;
    Ok(Release {
        result: Snapshot {
            source: "gleif".into(),
            revision: input.source_manifest.source_revision.clone(),
            scope: input.scope.clone(),
            as_of: input.as_of.clone(),
            profile_digest,
            namespace: "lei".into(),
            candidate_field: "name".into(),
            origin_ids: input.origin_ids.clone(),
            peak_buffered_records: package.peak_buffered_records,
            ..Snapshot::default()
        },
        lineage,
        manifest_digest: package.manifest_digest,
        content_digest: canonical_digest(&facts)?,
        delta: None,
        parts: input.parts.clone(),
        facts,
    })
}

struct Cut {
    snapshot: Snapshot,
    reader: Option<Reader>,
    keys: BTreeMap<String, Vec<ProviderFactRecord>>,
    names: BTreeMap<String, Vec<ProviderFactRecord>>,
}

impl Cut {
    fn open(
        path: &Path,
        cache: Option<&Path>,
        manifest: Option<&Path>,
        options: &BTreeMap<String, String>,
    ) -> ProviderSdkResult<Self> {
        let mut keys = BTreeMap::<String, Vec<ProviderFactRecord>>::new();
        let mut names = BTreeMap::<String, Vec<ProviderFactRecord>>::new();
        let (snapshot, reader) = match (cache, manifest) {
            (Some(db), None) if options.len() == 1 && options.contains_key("snapshot") => {
                let reader = Reader::open(db, &options["snapshot"])?;
                (reader.snapshot.clone(), Some(reader))
            }
            (None, Some(manifest)) if options.is_empty() => {
                let raw = frozen::bounded_bytes(manifest)?;
                let header: Value =
                    serde_json::from_slice(&raw).map_err(|_| invalid("invalid GLEIF input"))?;
                let release = if header["version"] == SNAPSHOT_VERSION {
                    local_release(manifest, &raw, path)?
                } else {
                    portable_release(manifest, path)?
                };
                let mut snapshot = release.result;
                snapshot.snapshot = release.manifest_digest;
                for fact in release.facts {
                    let key = keys.entry(fact.fields["value"].clone()).or_default();
                    let name = names.entry(fact.fields["name"].clone()).or_default();
                    if key.len() <= MAX_FANOUT {
                        key.push(fact.clone());
                    }
                    if name.len() <= MAX_FANOUT {
                        name.push(fact);
                    }
                }
                (snapshot, None)
            }
            _ => return Err(invalid("expected pinned index or frozen GLEIF input")),
        };
        Ok(Self {
            snapshot,
            reader,
            keys,
            names,
        })
    }
    fn lookup(&self, selector: Selector<'_>) -> ProviderSdkResult<Option<Vec<ProviderFactRecord>>> {
        if let Some(reader) = &self.reader {
            let hits = reader.lookup(selector, MAX_FANOUT)?;
            return Ok(hits.complete.then_some(hits.facts));
        }
        let bucket = match selector {
            Selector::Key(k) => self.keys.get(k),
            Selector::Candidate(n) => self.names.get(n),
        }
        .map_or(&[][..], Vec::as_slice);
        Ok((bucket.len() <= MAX_FANOUT).then(|| bucket.to_vec()))
    }
}

fn details(fact: &ProviderFactRecord) -> ProviderSdkResult<Value> {
    let mut value: Value = serde_json::from_str(
        fact.fields
            .get("detail")
            .ok_or_else(|| invalid("missing GLEIF detail"))?,
    )
    .map_err(|_| invalid("invalid GLEIF detail"))?;
    value["family"] = json!(fact.fields.get("family"));
    value["fact_key"] = json!(fact.fact_key);
    if fact.fields.contains_key("ambiguous_name") {
        value["reason"] = json!("ambiguous_name");
    }
    Ok(value)
}

fn source(snapshot: &Snapshot, locator: &Value) -> Value {
    json!({"channel":"frozen","id":"gleif","lineage":"gleif","ancestry":{"status":"known","origin_source_ids":snapshot.origin_ids},
        "content_hash":locator["source_digest"],"raw_locator":locator,
        "locator":format!("{}#{}:{}",locator["source_path"].as_str().unwrap_or_default(),locator["record_ordinal"],locator["field_path"].as_str().unwrap_or_default()),
        "snapshot":snapshot.snapshot,"profile_blake3":snapshot.profile_digest})
}

fn role_edges(
    snapshot: &Snapshot,
    groups: &BTreeMap<String, Vec<Value>>,
    grounded: &BTreeMap<String, String>,
    evidence: &mut Vec<Value>,
    withheld: &mut BTreeMap<&'static str, usize>,
) {
    let mut candidates = Vec::new();
    let mut parents = BTreeMap::<(&str, &str), BTreeSet<&str>>::new();
    let mut graph = petgraph::graphmap::DiGraphMap::<&str, ()>::new();
    for (id, group) in groups {
        let exceptions: BTreeSet<_> = group
            .iter()
            .filter_map(|row| row["category"].as_str())
            .collect();
        for edge in group
            .iter()
            .filter(|r| matches!(r["family"].as_str(), Some("relationship" | "successor")))
        {
            let Some(role) = edge["relation"].as_str() else {
                continue;
            };
            let Some(parent) = edge["subject"].as_str() else {
                continue;
            };
            let exception = match role {
                "parent_of" => Some("DIRECT_ACCOUNTING_CONSOLIDATION_PARENT"),
                "ultimate_parent_of" => Some("ULTIMATE_ACCOUNTING_CONSOLIDATION_PARENT"),
                _ => None,
            };
            let issue = if !edge["reason"].is_null() {
                Some("unsupported_relationship")
            } else if exception.is_some_and(|kind| exceptions.contains(kind)) {
                Some("reporting_exception")
            } else {
                None
            };
            if let Some(reason) = issue {
                *withheld.entry(reason).or_default() += 1;
                continue;
            }
            if role != "successor_of" {
                parents.entry((id, role)).or_default().insert(parent);
            }
            graph.add_edge(id.as_str(), parent, ());
            candidates.push((id.as_str(), parent, role, edge));
        }
    }
    let mut cycles = BTreeMap::new();
    for (index, component) in petgraph::algo::kosaraju_scc(&graph).into_iter().enumerate() {
        if component.len() > 1 {
            for node in component {
                cycles.insert(node, index);
            }
        }
    }
    for (child, parent, role, edge) in candidates {
        if parents.get(&(child, role)).is_some_and(|ids| ids.len() > 1) {
            *withheld.entry("conflicting_parents").or_default() += 1;
            continue;
        }
        if cycles
            .get(child)
            .is_some_and(|component| cycles.get(parent) == Some(component))
        {
            *withheld.entry("cycle").or_default() += 1;
            continue;
        }
        if !grounded.contains_key(child) || !grounded.contains_key(parent) {
            *withheld.entry("ungrounded_endpoint").or_default() += 1;
            continue;
        }
        let inactive = |key: &str| {
            groups[key]
                .iter()
                .any(|row| row["family"] == "identity" && !row["reason"].is_null())
        };
        if inactive(parent) || (role != "successor_of" && inactive(child)) {
            *withheld.entry("inactive_endpoint").or_default() += 1;
            continue;
        }
        let subject = &grounded[parent];
        evidence.push(json!({"type":"related","left":subject,"right":grounded[child],
            "basis":{"relation":role,"subject":subject,"valid_time":edge["valid_time"],"provider_fact":edge},
            "source":source(snapshot,&edge["source"]),"asserted_by":"script:canon.gleif"}));
    }
}

pub(super) fn interpret(
    filings: &Path,
    path: &Path,
    cache: Option<&Path>,
    manifest: Option<&Path>,
    options: &BTreeMap<String, String>,
) -> ProviderSdkResult<Report> {
    let (policy, profile_digest) = profile(path)?;
    let cut = Cut::open(path, cache, manifest, options)?;
    let snapshot = &cut.snapshot;
    if snapshot.source != "gleif"
        || snapshot.namespace != "lei"
        || snapshot.profile_digest != profile_digest
        || snapshot.scope != policy.scope
        || snapshot.as_of != policy.as_of
        || snapshot.origin_ids.is_empty()
    {
        return Err(invalid("incompatible GLEIF snapshot"));
    }
    let bytes = frozen::bounded_bytes(filings)?;
    let (rows, bad_keys) = projection::read_filings_for_namespace(&bytes, Some("lei"))?;
    let origins: BTreeSet<_> = snapshot
        .origin_ids
        .iter()
        .map(|s| s.trim().to_owned())
        .collect();
    let mut components = BTreeSet::from([origins.clone()]);
    let mut surfaces = BTreeMap::<&str, BTreeSet<&str>>::new();
    for row in rows.values() {
        let ids = projection::origins(row);
        if !ids.is_empty() {
            crate::entity::session::merge_origin_components(&mut components, BTreeSet::from([ids]));
        }
        if let Some(name) = row["surface"].as_str() {
            surfaces
                .entry(name.trim())
                .or_default()
                .insert(row["keys"]["lei"].as_str().unwrap_or_default());
        }
    }
    let connected = components
        .into_iter()
        .find(|ids| !ids.is_disjoint(&origins))
        .ok_or_else(|| invalid("missing GLEIF ancestry"))?;
    let mut groups = BTreeMap::<String, Vec<Value>>::new();
    let mut grounded = BTreeMap::new();
    let mut observations = BTreeMap::new();
    let mut evidence = Vec::new();
    let mut matches = Vec::new();
    let mut withheld = BTreeMap::new();
    for (id, row) in &rows {
        let mut alternatives = Vec::new();
        let mut admit = || -> ProviderSdkResult<&'static str> {
            if row["entity_type"] != policy.grain {
                return Ok("grain_mismatch");
            }
            if row["context"]["scope"] != policy.scope {
                return Ok("scope_mismatch");
            }
            if row["attrs"]["as_of"] != policy.as_of {
                return Ok("stale");
            }
            if bad_keys.contains(id) {
                return Ok("invalid_lei");
            }
            let surface = row["surface"].as_str().unwrap_or_default().trim();
            let Some(key) = row["keys"]["lei"].as_str() else {
                let Some(found) = cut.lookup(Selector::Candidate(surface))? else {
                    return Ok("fanout_exceeded");
                };
                let mut ids = BTreeSet::new();
                for fact in &found {
                    if matches!(fact.fields["family"].as_str(), "identity" | "alternate") {
                        ids.insert(&fact.fields["value"]);
                        alternatives.push(details(fact)?);
                    }
                }
                return Ok(if ids.len() > 1 {
                    "ambiguous_name"
                } else {
                    "missing_lei"
                });
            };
            let Some(found) = cut.lookup(Selector::Key(key))? else {
                return Ok("fanout_exceeded");
            };
            for fact in &found {
                alternatives.push(details(fact)?);
            }
            let Some(identity) = alternatives.iter().find(|e| e["family"] == "identity") else {
                return Ok("missing");
            };
            let lineage = projection::origins(row);
            if lineage.is_empty() {
                return Ok("unknown_ancestry");
            }
            if !connected.is_disjoint(&lineage) {
                return Ok("shared_origin");
            }
            let name = identity["legal_name"]
                .as_str()
                .ok_or_else(|| invalid("missing indexed legal name"))?;
            if surfaces
                .get(name)
                .is_some_and(|keys| keys.iter().any(|k| *k != key))
            {
                return Ok("surface_conflict");
            }
            if surface != name
                && alternatives
                    .iter()
                    .any(|r| r["family"] == "alternate" && r["name"] == surface)
            {
                return Ok("historical_or_alternate_name");
            }
            if identity["reason"] == "inactive_entity"
                && alternatives
                    .iter()
                    .any(|r| r["family"] == "successor" && r["reason"].is_null())
            {
                // A filing can identify the former endpoint of a dated
                // succession without minting a new provider spelling for it.
                grounded.insert(key.to_owned(), id.clone());
                groups.insert(key.to_owned(), alternatives.clone());
                return Ok("inactive_entity");
            }
            if let Some(reason) = identity["reason"].as_str() {
                return Ok(match reason {
                    "inactive_entity" => "inactive_entity",
                    "ambiguous_name" => "ambiguous_name",
                    "jurisdiction_mismatch" => "jurisdiction_mismatch",
                    "registration_status" => "registration_status",
                    "future_recording" => "future_recording",
                    "outside_validity" => "outside_validity",
                    _ => "vetoed",
                });
            }
            let obs_id = format!(
                "gleif:{}",
                hash_bytes(format!("{}:{key}", snapshot.snapshot).as_bytes())
            );
            let citation = source(snapshot, &identity["lei_source"]);
            let obs = json!({"obs_id":obs_id,"entity_type":policy.grain,"surface":name,"keys":{"lei":key},
                "attrs":{"as_of":policy.as_of},"context":{"scope":policy.scope},"source":citation});
            if rows.contains_key(&obs_id)
                || crate::session::provider_observation(&obs.to_string(), 1).is_none()
            {
                return Err(invalid("invalid projected GLEIF observation"));
            }
            observations.insert(obs_id.clone(), obs);
            evidence.push(json!({"type":"same_key","left":id,"right":obs_id,"basis":{"namespace":"lei","value":key,
                "lei_source":identity["lei_source"],"name_source":identity["name_source"]},
                "source":citation,"asserted_by":"script:canon.gleif"}));
            grounded.insert(key.to_owned(), obs_id);
            groups.insert(key.to_owned(), alternatives.clone());
            Ok("selected")
        };
        let reason = admit()?;
        if reason != "selected" {
            *withheld.entry(reason).or_default() += 1;
        }
        matches.push(json!({"filing":id,"reason":reason,"alternatives":alternatives}));
    }
    let selected = evidence.len();
    role_edges(snapshot, &groups, &grounded, &mut evidence, &mut withheld);
    let observations: Vec<_> = observations.into_values().collect();
    Ok(Report {
        version: "canon.provider.search_evidence.v1",
        bindings: json!({"input_manifest":snapshot.snapshot,"profile":profile_digest,"filings":hash_bytes(&bytes),
            "observations":hash_bytes(&projection::jsonl(&observations)),"evidence":hash_bytes(&projection::jsonl(&evidence))}),
        selected,
        matches,
        withheld,
        observations,
        evidence,
    })
}
