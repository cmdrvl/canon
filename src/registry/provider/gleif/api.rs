//! Explicit API acquisition. Only a complete, verified traversal can become
//! a local snapshot. The offline reader checks the source chain independently.
use super::super::capture::{Get, GetReceipt, Limits};
use super::{ProviderOption, ProviderSchema, SNAPSHOT_VERSION, hash_bytes, lei, profile};
use crate::distribution::cache::{ContentCache, sha256_digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs,
    path::Path,
};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Shards = BTreeMap<&'static str, Vec<u8>>;
const ENDPOINT: &str = "https://api.gleif.org/api/v1/lei-records";
const VERSION: &str = "canon.gleif.api.v1";
const CAP: u64 = 4 * 1024 * 1024;

pub(super) fn options(schema: &mut ProviderSchema) {
    for (key, default, description) in [
        (
            "profile",
            None,
            "Local GLEIF match profile. Binds scope, as-of and profile digest.",
        ),
        (
            "revision",
            None,
            "Explicit immutable capture revision. Change it for a refresh.",
        ),
        (
            "base_url",
            Some(ENDPOINT),
            "GLEIF API v1 collection, or a numeric loopback HTTP twin.",
        ),
        (
            "query",
            Some("lei"),
            "Interpret the seed column as LEIs, individual records, legal names or full text.",
        ),
        (
            "relationships",
            Some("parents"),
            "Retrieve the linked accounting records and reporting exceptions.",
        ),
        ("page_size", Some("100"), "Page size, 1 to 200."),
        (
            "batch_size",
            Some("50"),
            "LEIs per filter request, 1 to 100.",
        ),
        (
            "max_pages",
            Some("100"),
            "Total accepted pages, including relationship records.",
        ),
        (
            "max_calls",
            Some("200"),
            "Total requests, including retries.",
        ),
        (
            "max_bytes",
            Some("33554432"),
            "Total downloaded bytes, including failed transfers.",
        ),
        (
            "deadline_ms",
            Some("300000"),
            "Wall time for the entire capture, including retries and cooldowns.",
        ),
    ] {
        let enum_values = match key {
            "query" => vec!["lei", "individual", "legal_name", "fulltext"],
            "relationships" => vec!["none", "parents", "children", "all"],
            _ => vec![],
        };
        let value_type = if !enum_values.is_empty() {
            "enum"
        } else if default.is_some_and(|v| v.parse::<u64>().is_ok()) {
            "integer"
        } else {
            "string"
        };
        schema.options.push(ProviderOption {
            key: key.into(),
            value_type: value_type.into(),
            required: false,
            secret: false,
            description: description.into(),
            enum_values: enum_values.into_iter().map(str::to_owned).collect(),
            default: default.map(str::to_owned),
            env_fallback: None,
            example: None,
        });
        schema
            .mutual_exclusions
            .push(vec!["snapshot".into(), key.into()]);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: String,
    method: String,
    endpoint: String,
    revision: String,
    scope: String,
    as_of: String,
    profile_blake3: String,
    query: String,
    seeds: Vec<String>,
    relationships: String,
    batch_size: usize,
    page_size: usize,
    limits: Limits,
    delay_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    request: Request,
    wire: GetReceipt,
    wire_sha256: String,
    coverage: Vec<Value>,
}

impl Request {
    fn new(seeds: &[String], config: &BTreeMap<String, String>, rate: Option<u64>) -> Result<Self> {
        let schema = super::schema();
        for (key, value) in config {
            if key == "snapshot"
                || value.trim().is_empty()
                || !schema.options.iter().any(|o| o.key == *key)
            {
                return Err("unknown or blank GLEIF capture option".into());
            }
        }
        let option = |key: &str| -> Result<String> {
            config
                .get(key)
                .cloned()
                .or_else(|| {
                    schema
                        .options
                        .iter()
                        .find(|o| o.key == key)?
                        .default
                        .clone()
                })
                .ok_or_else(|| format!("GLEIF capture requires {key}").into())
        };
        let number = |key: &str| -> Result<u64> { Ok(option(key)?.parse()?) };
        let (profile, profile_blake3) = profile(Path::new(&option("profile")?))?;
        let query = option("query")?;
        let mut unique = BTreeSet::new();
        for seed in seeds {
            unique.insert(if matches!(query.as_str(), "lei" | "individual") {
                lei(seed)?
            } else {
                seed.trim().to_owned()
            });
        }
        let request = Self {
            version: VERSION.into(),
            method: "GET".into(),
            endpoint: option("base_url")?,
            revision: option("revision")?,
            scope: profile.scope,
            as_of: profile.as_of,
            profile_blake3,
            query,
            seeds: unique.into_iter().collect(),
            relationships: option("relationships")?,
            batch_size: number("batch_size")?.try_into()?,
            page_size: number("page_size")?.try_into()?,
            limits: Limits {
                max_pages: number("max_pages")?.try_into()?,
                max_calls: number("max_calls")?.try_into()?,
                max_bytes: number("max_bytes")?,
                deadline_ms: number("deadline_ms")?,
            },
            delay_ms: rate.unwrap_or(1000),
        };
        request.validate()?;
        Ok(request)
    }
    fn validate(&self) -> Result<Url> {
        let endpoint = Url::parse(&self.endpoint)?;
        let local = endpoint.scheme() == "http"
            && matches!(endpoint.host_str(), Some("127.0.0.1" | "[::1]"));
        if !(local || self.endpoint == ENDPOINT)
            || endpoint.as_str() != self.endpoint
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || endpoint.path() != "/api/v1/lei-records"
        {
            return Err("GLEIF requires the API v1 collection or a loopback twin".into());
        }
        let limits = &self.limits;
        if self.version != VERSION
            || self.method != "GET"
            || self.revision.is_empty()
            || self.revision.len() > 100
            || !self
                .revision
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || !matches!(
                self.query.as_str(),
                "lei" | "individual" | "legal_name" | "fulltext"
            )
            || !matches!(
                self.relationships.as_str(),
                "none" | "parents" | "children" | "all"
            )
            || !(1..=200).contains(&self.page_size)
            || !(1..=100).contains(&self.batch_size)
            || !(1..=1000).contains(&limits.max_pages)
            || !(1..=3000).contains(&limits.max_calls)
            || !(1..=128 * 1024 * 1024).contains(&limits.max_bytes)
            || !(1..=3_600_000).contains(&limits.deadline_ms)
            || !((if local { 1 } else { 1000 })..=60_000).contains(&self.delay_ms)
            || self.seeds.is_empty()
            || self.seeds.len() > 1000
            || self.seeds.windows(2).any(|v| v[0] >= v[1])
            || self.seeds.iter().any(|s| {
                s.is_empty()
                    || s.len() > 256
                    || s.contains(',')
                    || s.chars().any(char::is_control)
                    || matches!(self.query.as_str(), "lei" | "individual")
                        && lei(s).as_ref().ok() != Some(s)
            })
        {
            return Err("invalid GLEIF capture options or seed set".into());
        }
        Ok(endpoint)
    }
    fn digest(&self) -> Result<String> {
        Ok(sha256_digest(&serde_json::to_vec(self)?))
    }
}

fn field<'a>(value: &'a Value, field: &str) -> Result<&'a str> {
    value[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing GLEIF response attribute".into())
}

fn page_url(base: &Url, page: usize, size: usize) -> Url {
    let mut url = base.clone();
    url.query_pairs_mut()
        .append_pair("page[number]", &page.to_string())
        .append_pair("page[size]", &size.to_string());
    url
}

fn continuation(base: &Url, next: &str, expected: &Url) -> Result<()> {
    let target = base.join(next)?;
    if target.origin() != expected.origin()
        || target.path() != expected.path()
        || target.fragment().is_some()
        || target.password().is_some()
        || !target.username().is_empty()
    {
        return Err("foreign or invalid GLEIF continuation".into());
    }
    let params = |url: &Url| {
        let mut pairs: Vec<_> = url.query_pairs().into_owned().collect();
        pairs.sort();
        pairs
    };
    if params(&target) != params(expected) {
        return Err("GLEIF continuation changed the query".into());
    }
    Ok(())
}

fn records(
    get: &mut Get<'_>,
    base: &Url,
    kind: &str,
    size: usize,
    single: bool,
    validate: impl Fn(&Value) -> Result<()>,
) -> Result<Vec<Value>> {
    let mut rows = BTreeMap::new();
    let mut total = None;
    let mut number = 1;
    loop {
        let url = if single {
            base.clone()
        } else {
            page_url(base, number, size)
        };
        let raw = get.page(&url, number > 1, CAP, None)?;
        let page: Value = serde_json::from_slice(&raw)?;
        if page.get("errors").is_some() {
            return Err("GLEIF returned errors".into());
        }
        let data = if single {
            std::slice::from_ref(&page["data"])
        } else {
            page["data"].as_array().ok_or("invalid GLEIF page")?
        };
        let next = match &page["links"]["next"] {
            Value::Null => None,
            Value::String(s) if !s.is_empty() => Some(s.as_str()),
            _ => return Err("invalid GLEIF continuation".into()),
        };
        if single {
            if next.is_some() {
                return Err("unexpected continuation for GLEIF record".into());
            }
        } else {
            let meta = &page["meta"]["pagination"];
            let count = meta["total"].as_u64().ok_or("missing GLEIF page total")?;
            let last = count.div_ceil(size as u64).max(1);
            if count > super::MAX_ROWS as u64
                || total.is_some_and(|n| n != count)
                || meta["currentPage"] != number
                || meta["perPage"] != size
                || meta["lastPage"] != last
                || data.len() != ((count as usize).saturating_sub(rows.len())).min(size)
                || next.is_some() != ((number as u64) < last)
            {
                return Err("incomplete or inconsistent GLEIF pagination".into());
            }
            total = Some(count);
        }
        if let Some(next) = next {
            continuation(base, next, &page_url(base, number + 1, size))?;
        }
        let mut seen = BTreeSet::new();
        for record in data {
            let id = field(record, "id")?;
            if record.get("_wire").is_some()
                || record["type"] != kind
                || rows.contains_key(id)
                || !seen.insert(id)
            {
                return Err("invalid or repeated GLEIF record identity".into());
            }
            validate(record)?;
            if kind == "lei-records"
                && let Some(links) = record.get("relationships")
            {
                let links = links.as_object().ok_or("invalid GLEIF relationships")?;
                for (key, link) in links {
                    if matches!(
                        key.as_str(),
                        "direct-parent"
                            | "ultimate-parent"
                            | "direct-children"
                            | "ultimate-children"
                    ) && !link["links"].is_object()
                    {
                        return Err("invalid GLEIF relationship links".into());
                    }
                }
            }
        }
        let receipt = get.admit(&url, &raw)?;
        let digest = hash_bytes(&raw);
        for (i, record) in data.iter().enumerate() {
            let mut value = record.clone();
            let pointer = if single {
                "/data".into()
            } else {
                format!("/data/{i}")
            };
            value["_wire"] = json!({"source_path":format!("oci/blobs/sha256/{}",&receipt.response_sha256[7..]),
                "response_sha256":receipt.response_sha256,"source_digest":digest,"request_url":url.as_str(),
                "record_ordinal":i+1,"line_number":1,"pointer":pointer});
            rows.insert(field(record, "id")?.to_owned(), value);
        }
        if next.is_none() {
            break;
        }
        number += 1;
    }
    if total.is_some_and(|n| n != rows.len() as u64) {
        return Err("GLEIF count mismatch".into());
    }
    Ok(rows.into_values().collect())
}

fn entity(record: &Value) -> Result<Value> {
    let data = &record["attributes"];
    let id = lei(field(data, "lei")?)?;
    if record["id"] != id {
        return Err("mismatched GLEIF LEI".into());
    }
    let entity = &data["entity"];
    let registration = &data["registration"];
    let mut row = json!({"lei":id,"legal_name":field(&entity["legalName"],"name")?,
        "entity_status":field(entity,"status")?,"registration_status":field(registration,"status")?,
        "jurisdiction":entity["legalJurisdiction"],"recorded_at":registration["lastUpdateDate"]});
    if let Some(wire) = record.get("_wire") {
        row["_wire"] = wire.clone();
    }
    if let Some(other) = entity["otherNames"].as_array() {
        row["other_names"] = json!(other);
    }
    let successors = if let Some(items) = entity["successorEntities"].as_array() {
        items.as_slice()
    } else if entity["successorEntity"]["lei"].is_string()
        || entity["successorEntity"]["name"].is_string()
    {
        if row["_wire"].is_object() {
            row["_wire"]["singular_successor"] = json!(true);
        }
        std::slice::from_ref(&entity["successorEntity"])
    } else {
        &[]
    };
    let mut normalized = Vec::new();
    for (i, item) in successors.iter().enumerate() {
        let mut target = json!({"lei":item["lei"],"name":item["name"]});
        if let Some(id) = item["lei"].as_str() {
            lei(id)?;
            let mut events = Vec::new();
            for (g, group) in entity["eventGroups"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                for (e, event) in group["events"].as_array().into_iter().flatten().enumerate() {
                    if event["status"] == "COMPLETED"
                        && event["type"] == "MERGERS_AND_ACQUISITIONS"
                        && event["affectedFields"].as_array().is_some_and(|fields| {
                            fields.iter().any(|v| {
                                v["value"] == id
                                    && v["xpath"]
                                        .as_str()
                                        .is_some_and(|s| s.ends_with("/lei:SuccessorLEI"))
                            })
                        })
                    {
                        events.push((g, e, event));
                    }
                }
            }
            if let [(g, e, event)] = events.as_slice() {
                target["effective_date"] = json!(field(event, "effectiveDate")?);
                target["recorded_at"] = json!(field(event, "recordedDate")?);
                if row["_wire"].is_object() {
                    let prefix = format!("entity/eventGroups/{g}/events/{e}");
                    row["_wire"]["event_sources"][format!("/successors/{i}/effective_date")] =
                        json!(format!("{prefix}/effectiveDate"));
                    row["_wire"]["event_sources"][format!("/successors/{i}/recorded_at")] =
                        json!(format!("{prefix}/recordedDate"));
                }
            }
        } else {
            field(item, "name")?;
        }
        normalized.push(target);
    }
    if !normalized.is_empty() {
        row["successors"] = json!(normalized);
    }
    Ok(row)
}

fn relationship(record: &Value, owner: &str, role: &str, child: bool) -> Result<Value> {
    let attributes = &record["attributes"];
    let rel = &attributes["relationship"];
    let start = lei(field(&rel["startNode"], "id")?)?;
    let end = lei(field(&rel["endNode"], "id")?)?;
    let expected = if role == "direct" {
        "IS_DIRECTLY_CONSOLIDATED_BY"
    } else {
        "IS_ULTIMATELY_CONSOLIDATED_BY"
    };
    if (if child { &end } else { &start }) != owner
        || rel["type"] != expected
        || rel["startNode"]["type"] != "LEI"
        || rel["endNode"]["type"] != "LEI"
    {
        return Err("GLEIF relationship endpoint or role mismatch".into());
    }
    let mut row = json!({"start_node_id":start,"end_node_id":end,"relationship_type":expected,
        "relationship_status":field(rel,"status")?,"recorded_at":attributes["registration"]["lastUpdateDate"],
        "registration_status":field(&attributes["registration"],"status")?,"_wire":record["_wire"]});
    if let Some(periods) = rel["periods"].as_array() {
        for (i, period) in periods.iter().enumerate() {
            row[format!("period_{}_type", i + 1)] = period["type"].clone();
            row[format!("period_{}_start_date", i + 1)] = period["startDate"].clone();
            if let Some(end) = period.get("endDate").filter(|v| !v.is_null()) {
                row[format!("period_{}_end_date", i + 1)] = end.clone();
            }
        }
    }
    Ok(row)
}

#[derive(Default)]
struct Batch {
    entities: BTreeMap<String, Value>,
    relations: BTreeMap<String, Value>,
    exceptions: BTreeMap<String, Value>,
    coverage: Vec<Value>,
}

fn insert(rows: &mut BTreeMap<String, Value>, record: &Value, row: Value) -> Result<()> {
    let id = field(record, "id")?;
    if let Some(old) = rows.get(id) {
        let payload = |value: &Value| {
            let mut copy = value.clone();
            copy.as_object_mut()
                .expect("validated record")
                .remove("_wire");
            copy
        };
        if payload(old) != payload(&row) {
            return Err("inconsistent GLEIF record across queries".into());
        }
    } else {
        rows.insert(id.to_owned(), row);
    }
    Ok(())
}

struct Link {
    role: &'static str,
    suffix: &'static str,
    kind: &'static str,
    child: bool,
    url: Url,
}

fn links(request: &Request, endpoint: &Url, record: &Value) -> Result<Vec<Link>> {
    let mut result = Vec::new();
    let owner = field(record, "id")?;
    let links = &record["relationships"];
    for role in ["direct", "ultimate"] {
        let parent = &links[format!("{role}-parent")]["links"];
        let children = &links[format!("{role}-children")]["links"];
        let parents = matches!(request.relationships.as_str(), "parents" | "all");
        for (enabled, link, suffix, kind, child) in [
            (
                parents,
                &parent["relationship-record"],
                "parent-relationship",
                "relationship-records",
                false,
            ),
            (
                parents,
                &parent["reporting-exception"],
                "parent-reporting-exception",
                "reporting-exceptions",
                false,
            ),
            (
                matches!(request.relationships.as_str(), "children" | "all"),
                &children["relationship-records"],
                "child-relationships",
                "relationship-records",
                true,
            ),
        ] {
            if !enabled || link.is_null() {
                continue;
            }
            let link = link.as_str().ok_or("invalid GLEIF relationship link")?;
            let url = Url::parse(&format!("{endpoint}/{owner}/{role}-{suffix}"))?;
            continuation(endpoint, link, &url)?;
            result.push(Link {
                role,
                suffix,
                kind,
                child,
                url,
            });
        }
    }
    Ok(result)
}

impl Batch {
    fn acquire(request: &Request, get: &mut Get<'_>) -> Result<Self> {
        let endpoint = request.validate()?;
        let mut batch = Self::default();
        let size = if request.query == "lei" {
            request.batch_size
        } else {
            1
        };
        for seeds in request.seeds.chunks(size) {
            let mut url = endpoint.clone();
            let single = request.query == "individual";
            if single {
                url.path_segments_mut()
                    .map_err(|_| "invalid GLEIF endpoint")?
                    .push(&seeds[0]);
            } else {
                let filter = match request.query.as_str() {
                    "lei" => "filter[lei]",
                    "legal_name" => "filter[entity.legalName]",
                    "fulltext" => "filter[fulltext]",
                    _ => return Err("invalid GLEIF query".into()),
                };
                url.query_pairs_mut().append_pair(filter, &seeds.join(","));
            }
            let rows = records(
                get,
                &url,
                "lei-records",
                request.page_size,
                single,
                |record| {
                    let row = entity(record)?;
                    links(request, &endpoint, record)?;
                    if matches!(request.query.as_str(), "lei" | "individual")
                        && !seeds.iter().any(|s| s == &row["lei"])
                    {
                        return Err("unrequested LEI returned".into());
                    }
                    Ok(())
                },
            )?;
            let mut found = BTreeSet::new();
            for record in rows {
                let id = field(&record["attributes"], "lei")?;
                found.insert(id.to_owned());
                insert(&mut batch.entities, &record, record.clone())?;
            }
            let missing = if matches!(request.query.as_str(), "lei" | "individual") {
                seeds
                    .iter()
                    .filter(|s| !found.contains(*s))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            batch.coverage.push(json!({"query":request.query,"requested":seeds,"found":found,"missing":missing,"count":found.len(),"complete":true}));
        }
        for (owner, entity) in &batch.entities {
            for Link {
                role,
                suffix,
                kind,
                child,
                url: expected,
            } in links(request, &endpoint, entity)?
            {
                let rows = records(get, &expected, kind, request.page_size, !child, |record| {
                    if kind == "reporting-exceptions" {
                        let attrs = &record["attributes"];
                        let category =
                            format!("{}_ACCOUNTING_CONSOLIDATION_PARENT", role.to_uppercase());
                        if attrs["lei"] != *owner || attrs["category"] != category {
                            return Err("GLEIF exception endpoint or role mismatch".into());
                        }
                        field(attrs, "reason")?;
                    } else {
                        relationship(record, owner, role, child)?;
                    }
                    Ok(())
                })?;
                batch.coverage.push(json!({"query":format!("{role}-{suffix}"),"requested":[owner],"count":rows.len(),"complete":true}));
                for record in rows {
                    if kind == "reporting-exceptions" {
                        let attrs = &record["attributes"];
                        let category =
                            format!("{}_ACCOUNTING_CONSOLIDATION_PARENT", role.to_uppercase());
                        if attrs["lei"] != *owner || attrs["category"] != category {
                            return Err("GLEIF exception endpoint or role mismatch".into());
                        }
                        let row = json!({"lei":owner,"exception_category":category,"exception_reason1":field(attrs,"reason")?,"_wire":record["_wire"]});
                        insert(&mut batch.exceptions, &record, row)?;
                    } else {
                        let row = relationship(&record, owner, role, child)?;
                        insert(&mut batch.relations, &record, row)?;
                    }
                }
            }
        }
        if batch.entities.len() + batch.relations.len() + batch.exceptions.len() > super::MAX_ROWS {
            return Err("GLEIF capture cohort limit".into());
        }
        Ok(batch)
    }

    fn manifest(self, request: &Request, wire: GetReceipt) -> Result<(Vec<u8>, Shards)> {
        let mut files = BTreeMap::new();
        let mut data = BTreeMap::new();
        let entities = self
            .entities
            .values()
            .map(entity)
            .collect::<Result<Vec<_>>>()?;
        for (path, rows) in [
            ("l1.json", entities),
            ("l2.json", self.relations.into_values().collect()),
            ("exceptions.json", self.exceptions.into_values().collect()),
        ] {
            let bytes = serde_json::to_vec(&rows)?;
            files.insert(path, hash_bytes(&bytes));
            data.insert(path, bytes);
        }
        let wire_sha256 = sha256_digest(&serde_json::to_vec(&wire)?);
        let receipt = Receipt {
            request: request.clone(),
            wire,
            wire_sha256,
            coverage: self.coverage,
        };
        let raw = serde_json::to_vec(
            &json!({"version":SNAPSHOT_VERSION,"scope":request.scope,"as_of":request.as_of,
            "profile_blake3":request.profile_blake3,"origin_ids":["gleif"],"level1":["l1.json"],
            "level2":["l2.json"],"exceptions":["exceptions.json"],"files":files,"capture":receipt}),
        )?;
        if raw.len() > 4 * 1024 * 1024 {
            return Err("GLEIF receipt too large".into());
        }
        Ok((raw, data))
    }
}

pub(super) fn verify(path: &Path, raw: &[u8], receipt: &Receipt) -> Result<()> {
    if receipt.wire_sha256 != sha256_digest(&serde_json::to_vec(&receipt.wire)?) {
        return Err("GLEIF receipt digest mismatch".into());
    }
    let request = &receipt.request;
    let root = path.parent().ok_or("missing capture directory")?;
    let cache = ContentCache::read_only(root);
    let mut get = Get::replay(&cache, &receipt.wire, &request.digest()?, &request.limits)?;
    let result = Batch::acquire(request, &mut get)?;
    let (expected, files) = result.manifest(request, get.finish()?)?;
    if raw != expected {
        return Err("GLEIF snapshot does not match capture".into());
    }
    for (name, content) in files {
        if fs::read(root.join(name))? != content {
            return Err("GLEIF projection changed".into());
        }
    }
    Ok(())
}

pub(crate) fn capture(
    seeds: &[String],
    config: &BTreeMap<String, String>,
    base: &Path,
    delay: Option<u64>,
    replay: bool,
) -> Result<Value> {
    let request = Request::new(seeds, config, delay)?;
    let digest = request.digest()?;
    let root = base.join("gleif").join(&digest[7..]);
    let path = root.join("input.json");
    let cache = ContentCache::new(&root);
    if !path.try_exists()? && !replay {
        let mut get = Get::begin(
            &cache,
            base,
            &digest,
            "gleif",
            request.limits.clone(),
            request.delay_ms,
        )?;
        if !path.try_exists()? {
            let batch = Batch::acquire(&request, &mut get)?;
            let (raw, files) = batch.manifest(&request, get.finish()?)?;
            for (name, bytes) in files {
                super::super::capture::write_state(&root.join(name), &bytes)?;
            }
            super::super::capture::write_state(&path, &raw)?;
        }
    }
    let bytes = super::frozen::bounded_bytes(&path)?;
    let local: super::Local = serde_json::from_slice(&bytes)?;
    let receipt = local.capture.ok_or("missing GLEIF receipt")?;
    if receipt.request.digest()? != digest {
        return Err("GLEIF request pin mismatch".into());
    }
    verify(&path, &bytes, &receipt)?;
    Ok(
        json!({"version":VERSION,"manifest":path,"manifest_blake3":hash_bytes(&bytes),"request_sha256":digest,
        "coverage":receipt.coverage,"calls":receipt.wire.calls,"bytes":receipt.wire.bytes,"pages":receipt.wire.pages}),
    )
}
