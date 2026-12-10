//! Acquire and replay OpenFIGI search pages without assigning instrument identities.

use super::{
    OpenFigiProvider, ProviderExample, ProviderOption, ProviderSchema, RateLimit, RegistryProvider,
    openfigi_agent_builder, openfigi_auth_header_value, openfigi_mapping_filters,
    send_openfigi_request,
};
use crate::distribution::cache::{ContentCache, sha256_digest};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    thread,
    time::Duration,
};

const SEARCH_URL: &str = "https://api.openfigi.com/v3/search";
const DEFAULT_MAX_PAGES: usize = 10;
const MAX_PAGES: usize = 150;
const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn schema() -> ProviderSchema {
    let mut schema = OpenFigiProvider.schema();
    schema.id = "openfigi-search".into();
    schema.name = "OpenFIGI Search".into();
    schema.description =
        "Collect and replay instrument candidates with canon registry search; produces no mappings"
            .into();
    schema.seed_columns = vec!["query".into()];
    schema.id_types.clear();
    schema.id_type_inference.clear();
    schema.options.retain(|option| option.key != "id_type");
    for option in &mut schema.options {
        match option.key.as_str() {
            "base_url" => {
                option.description = "OpenFIGI search endpoint or a local twin endpoint".into();
                option.default = Some(SEARCH_URL.into());
                option.example = Some("http://127.0.0.1:8080/v3/search".into());
            }
            "api_key" => {
                option.description =
                    "OpenFIGI API key for live searches; raises the rate limit".into();
            }
            _ => {}
        }
    }
    schema.options.push(ProviderOption {
        key: "stateCode".into(),
        value_type: "string".into(),
        required: false,
        secret: false,
        description: "OpenFIGI state code filter".into(),
        enum_values: Vec::new(),
        env_fallback: None,
        default: None,
        example: Some("NY".into()),
    });
    schema.options.push(ProviderOption {
        key: "max_pages".into(),
        value_type: "integer".into(),
        required: false,
        secret: false,
        description:
            "Page limit per query, from 1 to 150. A remaining cursor marks results incomplete."
                .into(),
        enum_values: Vec::new(),
        env_fallback: None,
        default: Some(DEFAULT_MAX_PAGES.to_string()),
        example: Some("5".into()),
    });
    schema.examples = vec![ProviderExample {
        title: "Collect U.S. dollar corporate instruments for a named issuer".into(),
        provider_config: vec!["marketSecDes=Corp".into(), "currency=USD".into()],
    }];
    schema
}

pub(crate) struct SearchOptions {
    endpoint: String,
    filters: BTreeMap<String, Value>,
    max_pages: usize,
    credential: Option<String>,
    rate_limit: RateLimit,
}

impl SearchOptions {
    pub(crate) fn new(
        config: &BTreeMap<String, String>,
        rate_limit_ms: Option<u64>,
        replay: bool,
    ) -> Result<Self, Box<dyn Error>> {
        let schema = schema();
        for (key, value) in config {
            if !schema.options.iter().any(|option| &option.key == key) {
                return Err(format!("Unknown OpenFIGI search option {key}").into());
            }
            if value.trim().is_empty() {
                return Err(format!("OpenFIGI search option {key} must be nonblank").into());
            }
        }
        let endpoint = config.get("base_url").map_or(SEARCH_URL, |url| url.trim());
        let https = endpoint.strip_prefix("https://");
        let http = endpoint.strip_prefix("http://");
        let local_http = http.is_some_and(|rest| {
            let authority = rest.split('/').next().unwrap_or_default();
            ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
                authority == *host
                    || authority
                        .strip_prefix(host)
                        .and_then(|rest| rest.strip_prefix(':'))
                        .is_some_and(|port| port.parse::<u16>().is_ok())
            })
        });
        if (!https.is_some_and(|rest| !rest.starts_with('/') && !rest.is_empty()) && !local_http)
            || endpoint.contains(['@', '?', '#', '\\'])
            || endpoint.chars().any(char::is_whitespace)
        {
            return Err("OpenFIGI search base_url must be HTTPS or loopback HTTP, without credentials, query, or fragment".into());
        }
        let max_pages = config
            .get("max_pages")
            .map_or(Ok(DEFAULT_MAX_PAGES), |value| value.trim().parse::<usize>())
            .ok()
            .filter(|pages| (1..=MAX_PAGES).contains(pages))
            .ok_or("OpenFIGI search max_pages must be an integer from 1 to 150")?;
        let mut filters = openfigi_mapping_filters(config)?;
        if let Some(state_code) = config.get("stateCode") {
            filters.insert("stateCode".into(), json!(state_code.trim()));
        }
        let credential = if replay {
            None
        } else {
            openfigi_auth_header_value(config)
        };
        let default_delay = if credential.is_some() { 3_000 } else { 12_000 };
        let rate_limit = RateLimit {
            delay_ms: rate_limit_ms
                .filter(|delay| *delay > 0)
                .unwrap_or(default_delay),
        };
        Ok(Self {
            endpoint: endpoint.into(),
            filters,
            max_pages,
            credential,
            rate_limit,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchRequest {
    endpoint: String,
    query: String,
    filters: BTreeMap<String, Value>,
    max_pages: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: ReceiptVersion,
    request: SearchRequest,
    pages: Vec<PageReceipt>,
}

#[derive(Debug, Serialize, Deserialize)]
enum ReceiptVersion {
    #[serde(rename = "canon.openfigi.search_receipt.v1")]
    V1,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageReceipt {
    start: Option<String>,
    queried_utc: String,
    response_sha256: String,
}

#[derive(Deserialize)]
struct SearchPage {
    data: Option<Vec<Value>>,
    next: Option<String>,
    error: Option<String>,
}

fn read_page(raw: &[u8]) -> Result<(Vec<Value>, Option<String>), Box<dyn Error>> {
    let page: SearchPage =
        serde_json::from_slice(raw).map_err(|_| "Malformed OpenFIGI search response")?;
    if page.error.is_some() {
        return Err("OpenFIGI returned an error in the search response".into());
    }
    let data = page
        .data
        .ok_or("OpenFIGI search response is missing its data array")?;
    if data.iter().any(|record| {
        !record
            .get("figi")
            .and_then(Value::as_str)
            .is_some_and(|figi| !figi.trim().is_empty())
    }) {
        return Err("OpenFIGI search response contains a candidate without a FIGI".into());
    }
    if page
        .next
        .as_ref()
        .is_some_and(|cursor| cursor.trim().is_empty())
    {
        return Err("OpenFIGI search returned a blank cursor".into());
    }
    Ok((data, page.next))
}

pub(crate) fn search(
    queries: &[String],
    options: &SearchOptions,
    cache_root: &Path,
    replay: bool,
) -> Result<Value, Box<dyn Error>> {
    let cache = if replay {
        ContentCache::read_only(cache_root)
    } else {
        ContentCache::new(cache_root)
    };
    let agent = openfigi_agent_builder().redirects(0).build();
    let mut candidate_sets = Vec::new();
    let mut sent_request = false;
    for query in queries {
        let request = SearchRequest {
            endpoint: options.endpoint.clone(),
            query: query.clone(),
            filters: options.filters.clone(),
            max_pages: options.max_pages,
        };
        let request_bytes = serde_json::to_vec(&request)?;
        let request_digest = sha256_digest(&request_bytes);
        let receipt_path = cache_root
            .join("openfigi-search")
            .join(format!("{}.json", &request_digest[7..]));
        let receipt_bytes = match fs::read(&receipt_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !replay => {
                ensure_no_credential(&request_bytes, options.credential.as_deref())?;
                let receipt = acquire(request.clone(), options, &agent, &cache, &mut sent_request)?;
                publish_receipt(&receipt_path, &receipt)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(format!("No OpenFIGI search receipt for {request_digest}; capture this query before replay").into());
            }
            Err(error) => return Err(error.into()),
        };
        let receipt: Receipt = serde_json::from_slice(&receipt_bytes)?;
        if receipt.request != request {
            return Err("OpenFIGI cache receipt does not match its search request".into());
        }
        candidate_sets.push(replay_receipt(receipt, &request_digest, &cache)?);
    }
    Ok(json!({"version":"canon.openfigi.search_candidates.v1","candidate_sets":candidate_sets}))
}

fn acquire(
    request: SearchRequest,
    options: &SearchOptions,
    agent: &ureq::Agent,
    cache: &ContentCache,
    sent_request: &mut bool,
) -> Result<Receipt, Box<dyn Error>> {
    let mut pages = Vec::new();
    let mut next = None;
    let mut seen = BTreeSet::new();
    for _ in 0..request.max_pages {
        let start = next.take();
        let mut body = serde_json::to_value(&request.filters)?;
        body["query"] = json!(request.query);
        if let Some(cursor) = &start {
            body["start"] = json!(cursor);
        }
        if *sent_request {
            thread::sleep(Duration::from_millis(options.rate_limit.delay_ms));
        }
        *sent_request = true;
        let (response, _) = send_openfigi_request(
            agent,
            &request.endpoint,
            options.credential.as_deref(),
            &body,
            Some(options.rate_limit),
        )
        .map_err(|error| match *error {
            ureq::Error::Status(status, _) => format!("OpenFIGI search HTTP status {status}"),
            ureq::Error::Transport(_) => "OpenFIGI search transport failed".into(),
        })?;
        if response.status() != 200 {
            return Err(format!(
                "Unexpected OpenFIGI search HTTP status {}",
                response.status()
            )
            .into());
        }
        let queried_utc = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut raw = Vec::new();
        response
            .into_reader()
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_RESPONSE_BYTES {
            return Err("OpenFIGI search page exceeded the response size limit".into());
        }
        ensure_no_credential(&raw, options.credential.as_deref())?;
        let (_, cursor) = read_page(&raw)?;
        if cursor
            .as_ref()
            .is_some_and(|value| !seen.insert(value.clone()))
        {
            return Err("OpenFIGI search repeated a pagination cursor".into());
        }
        let response_sha256 = sha256_digest(&raw);
        cache.put_blob(&response_sha256, &raw)?;
        pages.push(PageReceipt {
            start,
            queried_utc,
            response_sha256,
        });
        next = cursor;
        if next.is_none() {
            break;
        }
    }
    Ok(Receipt {
        version: ReceiptVersion::V1,
        request,
        pages,
    })
}

fn ensure_no_credential(bytes: &[u8], credential: Option<&str>) -> Result<(), Box<dyn Error>> {
    if let Some(credential) = credential {
        let json = serde_json::to_string(credential)?;
        let escaped = &json.as_bytes()[1..json.len() - 1];
        if [credential.as_bytes(), escaped].iter().any(|needle| {
            !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == *needle)
        }) {
            return Err(
                "OpenFIGI search refused to cache content containing the API credential".into(),
            );
        }
    }
    Ok(())
}

fn replay_receipt(
    receipt: Receipt,
    request_digest: &str,
    cache: &ContentCache,
) -> Result<Value, Box<dyn Error>> {
    if receipt.pages.is_empty() || receipt.pages.len() > receipt.request.max_pages {
        return Err("OpenFIGI cache receipt has an invalid page count".into());
    }
    let mut next = None;
    let mut seen = BTreeSet::new();
    let mut candidates = Vec::new();
    for (index, page) in receipt.pages.iter().enumerate() {
        if page.start != next || (index > 0 && next.is_none()) {
            return Err("OpenFIGI cache receipt has a broken pagination chain".into());
        }
        if chrono::DateTime::parse_from_rfc3339(&page.queried_utc).is_err() {
            return Err("OpenFIGI cache receipt has an invalid capture time".into());
        }
        if !page.response_sha256.starts_with("sha256:") {
            return Err("OpenFIGI cache receipt requires a SHA-256 response digest".into());
        }
        let raw = cache
            .get_blob(&page.response_sha256)?
            .ok_or("OpenFIGI cache receipt references a missing response")?;
        let (data, cursor) = read_page(&raw)?;
        if cursor
            .as_ref()
            .is_some_and(|value| !seen.insert(value.clone()))
        {
            return Err("OpenFIGI cache receipt repeats a pagination cursor".into());
        }
        for record in data {
            candidates.push(json!({"page":index + 1,"record":record}));
        }
        next = cursor;
    }
    let truncated = next.is_some();
    if truncated && receipt.pages.len() != receipt.request.max_pages {
        return Err("OpenFIGI cache receipt ended before the page limit".into());
    }
    Ok(json!({
        "request_sha256": request_digest,
        "query": receipt.request.query,
        "filters": receipt.request.filters,
        "truncated": truncated,
        "status": if truncated { "incomplete_pagination" } else { "complete" },
        "page_receipts": receipt.pages,
        "candidates": candidates,
    }))
}

/// First successful capture owns the request receipt. Concurrent callers replay the winner.
fn publish_receipt(path: &Path, receipt: &Receipt) -> Result<Vec<u8>, Box<dyn Error>> {
    fs::create_dir_all(path.parent().ok_or("OpenFIGI receipt path has no parent")?)?;
    let bytes = serde_json::to_vec(receipt)?;
    let suffix = format!(
        "{}-{}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let stage = path.with_extension(format!("{suffix}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&stage)?;
    let publish = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    let publish = publish.and_then(|()| fs::hard_link(&stage, path));
    let cleanup = fs::remove_file(stage);
    match publish {
        Ok(()) => {
            cleanup?;
            Ok(bytes)
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            cleanup?;
            Ok(fs::read(path)?)
        }
        Err(error) => Err(error.into()),
    }
}
