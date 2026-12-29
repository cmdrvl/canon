//! Offline SEC submissions. Only a shared CIK can support an identity.
use super::{
    ProviderOption, ProviderSchema, frozen,
    index::{Reader, Release, Selector, Snapshot},
    projection::{self, Report},
};
use crate::{
    keys::{KeyNamespace, is_placeholder},
    provider_sdk::{
        ProviderFactRecord, ProviderSdkError, ProviderSdkErrorCode as Code, ProviderSdkResult,
        SourceRecordLocator, canonical_digest,
    },
    witness::hash_bytes,
};
use chrono::NaiveDate;
mod api;
pub(super) use api::capture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

pub(super) const SNAPSHOT_VERSION: &str = "canon.sec_edgar.snapshot.v1";
pub(super) const PROFILE_VERSION: &str = "canon.sec_edgar.match_profile.v1";
const MAX_MEMBER: u64 = 32 * 1024 * 1024;
const MAX_INDEX: u64 = 256 * 1024 * 1024;
const MAX_COHORT: usize = 10_000;

pub(super) fn schema() -> ProviderSchema {
    let mut schema=ProviderSchema {
        id: "sec-edgar".into(),
        name: "SEC EDGAR".into(),
        description: "Registrant evidence from an explicit SEC capture, pinned index or frozen input".into(),
        seed_columns: vec!["cik".into(),"name".into(),"ticker".into()],
        id_types: vec!["cik".into()],
        id_type_inference: BTreeMap::from([("cik".into(), "cik".into())]),
        options: vec![ProviderOption {
            key: "snapshot".into(),
            value_type: "string".into(),
            required: false,
            secret: false,
            description: "Required with --cache, the SQLite index from registry provider-index. Use --input-manifest alone for a frozen cut.".into(),
            enum_values: vec![],
            env_fallback: None,
            default: None,
            example: None,
        }],
        mutual_exclusions: vec![],
        interval_encoding: Some("formerNames [from,to)".into()),
        examples: vec![],
    };
    api::options(&mut schema);
    schema
}

fn invalid(message: &'static str) -> ProviderSdkError {
    ProviderSdkError::new(Code::ArtifactContract, message)
}

fn cik(value: &str) -> ProviderSdkResult<String> {
    KeyNamespace::Cik
        .canonicalise(value)
        .map_err(|_| invalid("invalid CIK"))
}

fn date(s: &str) -> ProviderSdkResult<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| chrono::DateTime::parse_from_rfc3339(s).map(|d| d.date_naive()))
        .map_err(|_| invalid("invalid submissions date"))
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
    sic: BTreeSet<String>,
    #[serde(default)]
    package_bindings: Option<frozen::Bindings>,
    #[serde(default)]
    projection: Option<frozen::Projection>,
}

fn profile(path: &Path) -> ProviderSdkResult<(Profile, String)> {
    let raw = frozen::bounded_bytes(path)?;
    let policy: Profile =
        serde_yaml::from_slice(&raw).map_err(|_| invalid("invalid SEC profile"))?;
    if policy.version != PROFILE_VERSION
        || policy.grain != "organisation"
        || policy.scope.trim().is_empty()
        || policy.as_of.len() != 10
        || policy
            .jurisdictions
            .iter()
            .chain(&policy.sic)
            .any(|v| v.trim().is_empty())
        || policy.projection.as_ref().is_some_and(|p| {
            p.namespace != "cik" || p.match_field != "cik" || p.surface_field != "name"
        })
    {
        return Err(invalid("incompatible SEC profile"));
    }
    date(&policy.as_of)?;
    Ok((policy, hash_bytes(&raw)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Local {
    version: String,
    scope: String,
    as_of: String,
    profile_blake3: String,
    origin_ids: BTreeSet<String>,
    index_dir: String,
    submissions_zip: Option<String>,
    submissions_dir: Option<String>,
    files: BTreeMap<String, String>,
    #[serde(default)]
    ciks: Vec<String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    capture: Option<api::Receipt>,
}

#[derive(Deserialize)]
struct Directory {
    fields: Vec<String>,
    data: Vec<Vec<Value>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Submission {
    cik: String,
    name: String,
    #[serde(default)]
    former_names: Vec<FormerName>,
    #[serde(default)]
    sic: String,
    #[serde(default)]
    sic_description: String,
    #[serde(default)]
    ein: Option<String>,
    #[serde(default)]
    state_of_incorporation: String,
    #[serde(default)]
    entity_type: String,
    #[serde(default)]
    tickers: Vec<String>,
    #[serde(default)]
    exchanges: Vec<Option<String>>,
}

#[derive(Deserialize, Serialize)]
struct FormerName {
    name: String,
    from: String,
    to: String,
}

fn read_limited(reader: impl Read, limit: u64) -> ProviderSdkResult<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("unreadable SEC input"))?;
    if bytes.len() as u64 > limit {
        return Err(ProviderSdkError::new(
            Code::ResourceLimitExceeded,
            "SEC input limit exceeded",
        ));
    }
    Ok(bytes)
}

fn verified(
    root: &Path,
    files: &BTreeMap<String, String>,
    path: &str,
    limit: u64,
) -> ProviderSdkResult<Vec<u8>> {
    let bytes = read_limited(frozen::open(root, path)?, limit)?;
    if files.get(path) != Some(&hash_bytes(&bytes)) {
        return Err(ProviderSdkError::new(
            Code::DigestMismatch,
            "SEC file pin changed",
        ));
    }
    Ok(bytes)
}

fn archive(
    root: &Path,
    files: &BTreeMap<String, String>,
    path: &str,
) -> ProviderSdkResult<zip::ZipArchive<File>> {
    let mut file = frozen::open(root, path)?;
    let bad = || invalid("invalid submissions archive");
    let mut digest = blake3::Hasher::new();
    std::io::copy(&mut file, &mut digest).map_err(|_| bad())?;
    if files.get(path) != Some(&format!("blake3:{}", digest.finalize())) {
        return Err(ProviderSdkError::new(
            Code::DigestMismatch,
            "submissions archive pin changed",
        ));
    }
    let archive = zip::ZipArchive::new(file.try_clone().map_err(|_| bad())?).map_err(|_| bad())?;
    // The ZIP reader indexes by member name. Count the actual central headers
    // too, since repeated names would otherwise silently replace earlier ones.
    file.seek(SeekFrom::Start(archive.central_directory_start()))
        .map_err(|_| bad())?;
    for _ in 0..archive.len() {
        let mut header = [0u8; 46];
        file.read_exact(&mut header).map_err(|_| bad())?;
        if &header[..4] != b"PK\x01\x02" {
            return Err(bad());
        }
        let skip: i64 = [28, 30, 32]
            .into_iter()
            .map(|i| i64::from(u16::from_le_bytes([header[i], header[i + 1]])))
            .sum();
        file.seek(SeekFrom::Current(skip)).map_err(|_| bad())?;
    }
    let mut marker = [0u8; 4];
    file.read_exact(&mut marker).map_err(|_| bad())?;
    if !matches!(&marker, b"PK\x05\x06" | b"PK\x06\x06") {
        return Err(invalid("duplicate or malformed ZIP directory"));
    }
    Ok(archive)
}

#[derive(Default)]
struct Shortlist {
    names: BTreeMap<String, BTreeSet<String>>,
    tickers: BTreeMap<(String, String), BTreeSet<String>>,
    ids: BTreeSet<String>,
}

impl Shortlist {
    fn read(company: &[u8], lookup: &[u8]) -> ProviderSdkResult<Self> {
        let directory: Directory =
            serde_json::from_slice(company).map_err(|_| invalid("invalid company index"))?;
        if directory.fields != ["cik", "name", "ticker", "exchange"] {
            return Err(invalid("unexpected company index columns"));
        }
        let mut index = Self::default();
        for row in directory.data {
            let [id, name, ticker, exchange] = row.as_slice() else {
                return Err(invalid("invalid company index row"));
            };
            let raw = id
                .as_str()
                .map(str::to_owned)
                .or_else(|| id.as_u64().map(|n| n.to_string()))
                .ok_or_else(|| invalid("missing CIK"))?;
            let id = cik(&raw)?;
            let name = name
                .as_str()
                .ok_or_else(|| invalid("missing company name"))?;
            index.ids.insert(id.clone());
            index
                .names
                .entry(name.trim().to_owned())
                .or_default()
                .insert(id.clone());
            if let (Some(t), Some(e)) = (ticker.as_str(), exchange.as_str()) {
                index
                    .tickers
                    .entry((t.to_owned(), e.to_owned()))
                    .or_default()
                    .insert(id);
            }
        }
        for bytes in lookup.split(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(bytes);
            let row = if matches!(line, std::borrow::Cow::Owned(_)) {
                bytes.iter().copied().map(char::from).collect::<String>()
            } else {
                line.into_owned()
            };
            let row = row.trim();
            if row.is_empty() {
                continue;
            }
            let (name, id) = row
                .strip_suffix(':')
                .and_then(|s| s.rsplit_once(':'))
                .ok_or_else(|| invalid("invalid CIK index row"))?;
            let id = cik(id)?;
            index.ids.insert(id.clone());
            index
                .names
                .entry(name.trim().to_owned())
                .or_default()
                .insert(id);
        }
        Ok(index)
    }
}

fn fact(
    entity: Submission,
    key: &str,
    path: &str,
    ordinal: u64,
    digest: &str,
    index: &Shortlist,
) -> ProviderSdkResult<ProviderFactRecord> {
    if cik(&entity.cik)? != key
        || entity.name.trim().is_empty()
        || is_placeholder(&entity.name)
        || entity.tickers.len() != entity.exchanges.len()
    {
        return Err(invalid("inconsistent submissions entity"));
    }
    let reused = entity.tickers.iter().zip(&entity.exchanges).any(|(t, e)| {
        e.as_ref().is_some_and(|exchange| {
            index
                .tickers
                .get(&(t.clone(), exchange.clone()))
                .is_some_and(|ids| ids.len() > 1)
        })
    });
    let ambiguous = index
        .names
        .get(entity.name.trim())
        .is_some_and(|ids| ids.iter().any(|id| id != key));
    let fields = BTreeMap::from([
        ("value".into(), key.to_owned()),
        ("identifier_namespace".into(), "cik".into()),
        ("name".into(), entity.name.trim().to_owned()),
        ("wire_cik".into(), format!("{key:0>10}")),
        ("ambiguous_name".into(), ambiguous.to_string()),
        ("reused_ticker".into(), reused.to_string()),
        (
            "entity".into(),
            serde_json::to_string(&entity).map_err(|_| invalid("invalid SEC entity"))?,
        ),
    ]);
    Ok(ProviderFactRecord {
        fact_key: key.into(),
        fact_schema: "canon.sec_edgar.entity.v1".into(),
        fields,
        source_digest: digest.into(),
        locator: SourceRecordLocator {
            source_path: path.into(),
            record_ordinal: ordinal,
            line_number: 1,
            field_path: Some("/cik".into()),
        },
    })
}

pub(super) fn local_release(
    manifest: &Path,
    raw: &[u8],
    policy: &Path,
) -> ProviderSdkResult<Release> {
    let local: Local = serde_json::from_slice(raw).map_err(|_| invalid("invalid SEC snapshot"))?;
    if let Some(receipt) = &local.capture {
        api::verify(manifest, raw, receipt).map_err(|_| invalid("invalid SEC capture receipt"))?;
    }
    let (profile, profile_digest) = profile(policy)?;
    if local.version != SNAPSHOT_VERSION
        || local.profile_blake3 != profile_digest
        || local.scope != profile.scope
        || local.as_of != profile.as_of
        || local.origin_ids.is_empty()
        || local.origin_ids.iter().any(|id| id.trim().is_empty())
        || local.submissions_zip.is_some() == local.submissions_dir.is_some()
    {
        return Err(invalid("incompatible SEC snapshot"));
    }
    let root = manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let company = format!("{}/company_tickers_exchange.json", local.index_dir);
    let lookup = format!("{}/cik-lookup-data.txt", local.index_dir);
    let index = Shortlist::read(
        &verified(root, &local.files, &company, MAX_INDEX)?,
        &verified(root, &local.files, &lookup, MAX_INDEX)?,
    )?;
    let mut selected = local
        .ciks
        .iter()
        .map(|s| cik(s))
        .collect::<ProviderSdkResult<BTreeSet<_>>>()?;
    for name in &local.names {
        let candidates = index
            .names
            .get(name)
            .ok_or_else(|| invalid("unknown shortlisted name"))?;
        selected.extend(candidates.iter().cloned());
    }
    if (selected.is_empty() && local.capture.is_none())
        || selected.len() > MAX_COHORT
        || !selected.is_subset(&index.ids)
    {
        return Err(invalid("invalid or incomplete SEC shortlist"));
    }
    let mut paths = BTreeSet::from([company, lookup]);
    let mut zip = local
        .submissions_zip
        .as_ref()
        .map(|path| archive(root, &local.files, path))
        .transpose()?;
    let mut facts = Vec::new();
    let mut names = BTreeMap::<String, usize>::new();
    for key in selected {
        let member = format!("CIK{key:0>10}.json");
        let (path, ordinal, bytes) =
            if let (Some(zip), Some(path)) = (&mut zip, &local.submissions_zip) {
                let offset = zip
                    .index_for_name(&member)
                    .ok_or_else(|| invalid("missing submissions member"))?;
                let entry = zip
                    .by_index(offset)
                    .map_err(|_| invalid("invalid submissions member"))?;
                (
                    path.clone(),
                    offset as u64 + 1,
                    read_limited(entry, MAX_MEMBER)?,
                )
            } else {
                let path = format!(
                    "{}/{member}",
                    local
                        .submissions_dir
                        .as_deref()
                        .ok_or_else(|| invalid("missing submissions directory"))?
                );
                let bytes = verified(root, &local.files, &path, MAX_MEMBER)?;
                (path, 1, bytes)
            };
        let entity: Submission =
            serde_json::from_slice(&bytes).map_err(|_| invalid("invalid entity JSON"))?;
        *names.entry(entity.name.trim().to_owned()).or_default() += 1;
        let mut fact = fact(entity, &key, &path, ordinal, &local.files[&path], &index)?;
        if let Some(receipt) = &local.capture {
            let page = receipt
                .submission(&member)
                .ok_or_else(|| invalid("missing SEC submissions receipt"))?;
            fact.fields
                .insert("response_sha256".into(), page.response_sha256.clone());
            fact.fields.insert(
                "request_url".into(),
                page.start
                    .clone()
                    .ok_or_else(|| invalid("missing SEC request URL"))?,
            );
        }
        fact.fields.insert("member".into(), member);
        fact.fields
            .insert("member_blake3".into(), hash_bytes(&bytes));
        paths.insert(path);
        facts.push(fact);
    }
    if paths.iter().ne(local.files.keys()) {
        return Err(invalid("unbound SEC snapshot file"));
    }
    for fact in &mut facts {
        if names[&fact.fields["name"]] > 1 {
            fact.fields.insert("ambiguous_name".into(), "true".into());
        }
    }
    let manifest_digest = hash_bytes(raw);
    let lineage = canonical_digest(
        &json!({"version":local.version,"scope":local.scope,"origins":local.origin_ids,"bindings":profile.package_bindings}),
    )?;
    Ok(Release {
        result: Snapshot {
            source: "sec-edgar".into(),
            revision: manifest_digest.clone(),
            scope: local.scope,
            as_of: local.as_of,
            profile_digest,
            namespace: "cik".into(),
            candidate_field: "name".into(),
            origin_ids: local.origin_ids.into_iter().collect(),
            peak_buffered_records: facts.len(),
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
    let (policy, digest) = profile(path)?;
    let release = portable(manifest, path, &policy)?;
    if release.result.profile_digest != digest {
        return Err(invalid("profile changed during verification"));
    }
    Ok(release)
}

fn portable(manifest: &Path, path: &Path, policy: &Profile) -> ProviderSdkResult<Release> {
    let (package, mut rows) = frozen::read_cited(manifest, path)?;
    let input = &package.input;
    if input.profile_version != PROFILE_VERSION
        || !input.complete
        || input.delta.is_some()
        || !input.pages.is_empty()
        || input.provider_manifest.mapping.fact_schema != "canon.sec_edgar.entity.v1"
        || policy.projection.is_none()
        || !package.package.quarantined_rows.is_empty()
        || package.package.facts.len() > MAX_COHORT
        || package.package.facts.is_empty()
    {
        return Err(invalid("incomplete SEC input"));
    }
    let mut shortlist = Shortlist::default();
    let mut entities = Vec::new();
    for source in &package.package.facts {
        let row = rows
            .remove(&source.fact_key)
            .ok_or_else(|| invalid("missing cited entity"))?;
        if row.get("operation").is_some_and(|op| op != "upsert")
            || source
                .fields
                .get("operation")
                .is_some_and(|op| op != "upsert")
        {
            return Err(invalid("invalid SEC record operation"));
        }
        let entity: Submission =
            serde_json::from_value(row).map_err(|_| invalid("invalid cited entity"))?;
        let key = cik(&entity.cik)?;
        if source.fields.get("value") != Some(&entity.cik)
            || source
                .fields
                .get("identifier_namespace")
                .map(String::as_str)
                != Some("cik")
            || source.fields.get("as_of") != Some(&policy.as_of)
            || !matches!(
                source.fields.get("veto").map(String::as_str),
                Some("true" | "false")
            )
            || !matches!(source.locator.field_path.as_deref(), Some("cik" | "/cik"))
        {
            return Err(invalid("inconsistent cited entity"));
        }
        if !shortlist.ids.insert(key.clone()) {
            return Err(invalid("duplicate CIK in SEC input"));
        }
        shortlist
            .names
            .entry(entity.name.trim().to_owned())
            .or_default()
            .insert(key.clone());
        for (ticker, exchange) in entity.tickers.iter().zip(&entity.exchanges) {
            let Some(exchange) = exchange else {
                continue;
            };
            shortlist
                .tickers
                .entry((ticker.clone(), exchange.clone()))
                .or_default()
                .insert(key.clone());
        }
        entities.push((key, entity, source));
    }
    let mut facts = Vec::new();
    for (key, entity, source) in entities {
        let mut record = fact(
            entity,
            &key,
            &source.locator.source_path,
            source.locator.record_ordinal,
            &source.source_digest,
            &shortlist,
        )?;
        record.locator = source.locator.clone();
        record
            .fields
            .insert("veto".into(), source.fields["veto"].clone());
        facts.push(record);
    }
    let lineage = canonical_digest(
        &json!({"source":input.source_manifest.source_id,"scope":input.scope,"origins":input.origin_ids,"bindings":input.package_bindings}),
    )?;
    Ok(Release {
        result: Snapshot {
            source: "sec-edgar".into(),
            revision: input.source_manifest.source_revision.clone(),
            scope: input.scope.clone(),
            as_of: input.as_of.clone(),
            profile_digest: input.profile_blake3.clone(),
            namespace: "cik".into(),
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

fn details(
    fact: &ProviderFactRecord,
    policy: &Profile,
) -> ProviderSdkResult<(Value, Option<&'static str>)> {
    let entity: Submission = serde_json::from_str(&fact.fields["entity"])
        .map_err(|_| invalid("invalid indexed entity"))?;
    let day = date(&policy.as_of)?;
    let locator = &fact.locator;
    let cite = |pointer: &str| {
        json!({
            "source_digest":fact.source_digest, "source_path":locator.source_path,
            "member":fact.fields.get("member"), "member_blake3":fact.fields.get("member_blake3"),
            "record_ordinal":locator.record_ordinal, "field_path":pointer
        })
    };
    let mut former = Vec::new();
    for (i, name) in entity.former_names.iter().enumerate() {
        let interval = date(&name.from)
            .ok()
            .zip(date(&name.to).ok())
            .filter(|(start, end)| start < end && !name.name.trim().is_empty());
        let active = interval.is_some_and(|(start, end)| start <= day && day < end);
        former.push(
            json!({"name":name.name,"from":name.from,"to":name.to,"active":active,
            "reason":if interval.is_none() { Some("invalid_period") } else { None },
            "name_source":cite(&format!("/formerNames/{i}/name")),
            "from_source":cite(&format!("/formerNames/{i}/from")),
            "to_source":cite(&format!("/formerNames/{i}/to"))}),
        );
    }
    let tickers: Vec<_> = entity.tickers.iter().zip(&entity.exchanges).enumerate()
        .map(|(i,(ticker,exchange))| json!({"ticker":ticker,"exchange":exchange,
            "ticker_source":cite(&format!("/tickers/{i}")),"exchange_source":cite(&format!("/exchanges/{i}"))})).collect();
    let mut fields = json!({});
    for (key, value) in [
        ("name", &entity.name),
        ("sic", &entity.sic),
        ("sicDescription", &entity.sic_description),
        ("stateOfIncorporation", &entity.state_of_incorporation),
        ("entityType", &entity.entity_type),
    ] {
        if !value.is_empty() {
            fields[key] = json!({"value":value,"source":cite(&format!("/{key}"))});
        }
    }
    if let Some(ein) = entity.ein.as_ref().filter(|s| !s.is_empty()) {
        fields["ein"] = json!({"value":ein,"source":cite("/ein")});
    }
    let reason = if fact.fields.get("veto").is_some_and(|v| v == "true") {
        Some("vetoed")
    } else if fact.fields["ambiguous_name"] == "true" {
        Some("ambiguous_name")
    } else if !policy.jurisdictions.is_empty()
        && !policy
            .jurisdictions
            .contains(&entity.state_of_incorporation)
    {
        Some("jurisdiction_mismatch")
    } else if !policy.sic.is_empty() && !policy.sic.contains(&entity.sic) {
        Some("sic_mismatch")
    } else {
        None
    };
    Ok((
        json!({"cik":fact.fact_key,"wire_cik":fact.fields["wire_cik"],"source":cite("/cik"),
        "fields":fields,"formerNames":former,"tickers":tickers,"reused_ticker":fact.fields["reused_ticker"]=="true"}),
        reason,
    ))
}

pub(super) fn interpret(
    filings: &Path,
    path: &Path,
    cache: Option<&Path>,
    manifest: Option<&Path>,
    options: &BTreeMap<String, String>,
) -> ProviderSdkResult<Report> {
    let (policy, profile_digest) = profile(path)?;
    let (snapshot, reader, portable) = match (cache, manifest) {
        (Some(database), None) if options.len() == 1 && options.contains_key("snapshot") => {
            let reader = Reader::open(database, &options["snapshot"])?;
            let snapshot = reader.snapshot.clone();
            if snapshot.source != "sec-edgar"
                || snapshot.namespace != "cik"
                || snapshot.profile_digest != profile_digest
                || snapshot.scope != policy.scope
                || snapshot.as_of != policy.as_of
                || snapshot.origin_ids.is_empty()
            {
                return Err(invalid("incompatible SEC index"));
            }
            (snapshot, Some(reader), BTreeMap::new())
        }
        (None, Some(manifest)) if options.is_empty() => {
            let raw = frozen::bounded_bytes(manifest)?;
            let header: Value =
                serde_json::from_slice(&raw).map_err(|_| invalid("invalid SEC input"))?;
            let release = if header["version"] == SNAPSHOT_VERSION {
                local_release(manifest, &raw, path)?
            } else {
                portable(manifest, path, &policy)?
            };
            if release.result.profile_digest != profile_digest {
                return Err(invalid("profile changed during verification"));
            }
            let mut snapshot = release.result;
            snapshot.snapshot = release.manifest_digest;
            let facts = release
                .facts
                .into_iter()
                .map(|f| (f.fact_key.clone(), f))
                .collect();
            (snapshot, None, facts)
        }
        _ => {
            return Err(invalid(
                "expected --input-manifest or --cache and snapshot pin",
            ));
        }
    };
    let bytes = frozen::bounded_bytes(filings)?;
    let (rows, invalid_keys) = projection::read_filings_for_namespace(&bytes, Some("cik"))?;
    let mut by_name = BTreeMap::<&str, Vec<&ProviderFactRecord>>::new();
    for fact in portable.values() {
        let bucket = by_name.entry(&fact.fields["name"]).or_default();
        if bucket.len() <= 100 {
            bucket.push(fact);
        }
    }
    let origins: BTreeSet<_> = snapshot
        .origin_ids
        .iter()
        .map(|s| s.trim().to_owned())
        .collect();
    let mut components = BTreeSet::from([origins.clone()]);
    let mut surfaces = BTreeMap::<&str, BTreeSet<String>>::new();
    for row in rows.values() {
        let ids = projection::origins(row);
        if !ids.is_empty() {
            crate::entity::session::merge_origin_components(&mut components, BTreeSet::from([ids]));
        }
        if let Some(name) = row["surface"].as_str() {
            let value = row["keys"]["cik"]
                .as_str()
                .and_then(|v| cik(v).ok())
                .unwrap_or_default();
            surfaces.entry(name.trim()).or_default().insert(value);
        }
    }
    let connected = components
        .into_iter()
        .find(|set| !set.is_disjoint(&origins))
        .ok_or_else(|| invalid("unbound SEC origins"))?;
    let mut matches = Vec::new();
    let mut withheld = BTreeMap::new();
    let mut observations = BTreeMap::new();
    let mut evidence = Vec::new();
    for (id, row) in &rows {
        let mut alternatives = Vec::new();
        let mut select = || -> ProviderSdkResult<&'static str> {
            if row["entity_type"] != policy.grain {
                return Ok("grain_mismatch");
            }
            if row["context"]["scope"] != policy.scope {
                return Ok("scope_mismatch");
            }
            if row["attrs"]["as_of"] != policy.as_of {
                return Ok("stale");
            }
            if invalid_keys.contains(id) {
                return Ok("invalid_cik");
            }
            let Some(raw) = row["keys"]["cik"].as_str() else {
                let surface = row["surface"].as_str().unwrap_or_default();
                let hits = if let Some(reader) = &reader {
                    let found = reader.lookup(Selector::Candidate(surface), 100)?;
                    if !found.complete {
                        return Ok("fanout_exceeded");
                    }
                    found.facts
                } else {
                    let bucket = by_name.get(surface).map_or(&[][..], Vec::as_slice);
                    if bucket.len() > 100 {
                        return Ok("fanout_exceeded");
                    }
                    bucket.iter().map(|fact| (*fact).clone()).collect()
                };
                for fact in &hits {
                    alternatives.push(details(fact, &policy)?.0);
                }
                return Ok(if hits.len() > 1 {
                    "ambiguous_name"
                } else {
                    "missing_cik"
                });
            };
            let Ok(key) = cik(raw) else {
                return Ok("invalid_cik");
            };
            let found = if let Some(reader) = &reader {
                reader.lookup(Selector::Key(&key), 1)?.facts.pop()
            } else {
                portable.get(&key).cloned()
            };
            let Some(fact) = found else {
                return Ok("missing");
            };
            let (details, reason) = details(&fact, &policy)?;
            alternatives.push(details.clone());
            if let Some(reason) = reason {
                return Ok(reason);
            }
            let spelling = row["surface"].as_str().unwrap_or_default().trim();
            let surface = fact.fields["name"].trim();
            if spelling != surface
                && (details["formerNames"].as_array().is_some_and(|names| {
                    names
                        .iter()
                        .any(|n| n["name"].as_str().is_some_and(|s| s.trim() == spelling))
                }) || details["tickers"]
                    .as_array()
                    .is_some_and(|pairs| pairs.iter().any(|pair| pair["ticker"] == spelling))
                    || details["fields"]["ein"]["value"] == spelling)
            {
                return Ok("historical_or_non_identity_surface");
            }
            let lineage = projection::origins(row);
            if lineage.is_empty() {
                return Ok("unknown_ancestry");
            }
            if !connected.is_disjoint(&lineage) {
                return Ok("shared_origin");
            }
            if surfaces
                .get(surface)
                .is_some_and(|keys| keys.iter().any(|k| k != &key))
            {
                return Ok("surface_conflict");
            }
            let obs_id = format!(
                "sec-edgar:{}",
                hash_bytes(format!("{}:{key}", snapshot.snapshot).as_bytes())
            );
            let mut source = json!({"channel":"frozen","id":"sec-edgar","lineage":"sec-edgar",
                "ancestry":{"status":"known","origin_source_ids":origins},
                "locator":format!("{}#{}:/cik",fact.locator.source_path,fact.locator.record_ordinal),
                "content_hash":fact.source_digest,"raw_locator":fact.locator,"member":fact.fields.get("member"),
                "snapshot":snapshot.snapshot,"profile_blake3":profile_digest});
            if let Some(digest) = fact.fields.get("response_sha256") {
                source["response_sha256"] = json!(digest);
                source["request_url"] = json!(fact.fields["request_url"]);
            }
            let obs = json!({"obs_id":obs_id,"entity_type":policy.grain,"surface":surface,"keys":{"cik":key},
                "attrs":{"as_of":policy.as_of},"context":{"scope":policy.scope},"source":source});
            if rows.contains_key(&obs_id)
                || crate::session::provider_observation(&obs.to_string(), 1).is_none()
            {
                return Err(invalid("invalid projected SEC observation"));
            }
            observations.insert(obs_id.clone(), obs);
            evidence.push(json!({"type":"same_key","left":id,"right":obs_id,"basis":{"namespace":"cik","value":key,
                "cik_source":details["source"],"name_source":details["fields"]["name"]["source"]},
                "source":source,"asserted_by":"script:canon.sec-edgar"}));
            Ok("selected")
        };
        let reason = select()?;
        if reason != "selected" {
            *withheld.entry(reason).or_default() += 1;
        }
        matches.push(json!({"filing":id,"reason":reason,"alternatives":alternatives}));
    }
    let observations: Vec<_> = observations.into_values().collect();
    Ok(Report {
        version: "canon.provider.search_evidence.v1",
        bindings: json!({"input_manifest":snapshot.snapshot,"profile":profile_digest,
            "filings":hash_bytes(&bytes),"observations":hash_bytes(&projection::jsonl(&observations)),
            "evidence":hash_bytes(&projection::jsonl(&evidence))}),
        matches,
        selected: evidence.len(),
        withheld,
        observations,
        evidence,
    })
}
