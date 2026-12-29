//! Acquire and replay OpenFIGI search pages without assigning instrument identities.

use super::{
    OpenFigiProvider, ProviderExample, ProviderOption, ProviderSchema, RateLimit, RegistryProvider,
    capture::{Capture, Limits, Page as PageReceipt, ensure_no_credential},
    openfigi_agent_builder, openfigi_auth_header_value, openfigi_mapping_filters,
};
use crate::distribution::cache::{ContentCache, sha256_digest};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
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
    for (key, kind, description) in [
        (
            "revision",
            "string",
            "Explicit refresh revision. Replay uses the same revision.",
        ),
        ("scope", "string", "Scope bound to this capture."),
        ("as_of", "string", "Capture cut date in YYYY-MM-DD format."),
        (
            "max_bytes",
            "integer",
            "Total response bytes including failed transfers.",
        ),
        (
            "max_calls",
            "integer",
            "Total calls including retries across resumptions.",
        ),
        (
            "deadline_ms",
            "integer",
            "Capture deadline including cooldown and retries.",
        ),
    ] {
        schema.options.push(ProviderOption {
            key: key.into(),
            value_type: kind.into(),
            required: false,
            secret: false,
            description: description.into(),
            enum_values: vec![],
            env_fallback: None,
            default: None,
            example: None,
        });
    }
    schema
}

pub(crate) struct SearchOptions {
    endpoint: String,
    filters: BTreeMap<String, Value>,
    max_pages: usize,
    credential: Option<String>,
    rate_limit: RateLimit,
    binding: Option<Binding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    adapter: String,
    method: String,
    scope: Option<String>,
    as_of: Option<String>,
    revision: Option<String>,
    limits: Limits,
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
        let binding = if [
            "revision",
            "scope",
            "as_of",
            "max_bytes",
            "max_calls",
            "deadline_ms",
        ]
        .iter()
        .any(|k| config.contains_key(*k))
        {
            let number = |key: &str, default: u64, upper: u64| -> Result<u64, Box<dyn Error>> {
                let value = config.get(key).map_or(Ok(default), |v| v.parse())?;
                if !(1..=upper).contains(&value) {
                    return Err("invalid capture limit".into());
                }
                Ok(value)
            };
            if let Some(date) = config.get("as_of") {
                chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")
                    .map_err(|_| "invalid capture date")?;
            }
            Some(Binding {
                adapter: "openfigi-search.v1".into(),
                method: "POST".into(),
                scope: config.get("scope").cloned(),
                as_of: config.get("as_of").cloned(),
                revision: config.get("revision").cloned(),
                limits: Limits {
                    max_pages,
                    max_bytes: number(
                        "max_bytes",
                        max_pages as u64 * MAX_RESPONSE_BYTES,
                        max_pages as u64 * MAX_RESPONSE_BYTES,
                    )?,
                    max_calls: number("max_calls", max_pages as u64 * 3, max_pages as u64 * 3)?
                        as u32,
                    deadline_ms: number("deadline_ms", 3_600_000, 3_600_000)?,
                },
            })
        } else {
            None
        };
        Ok(Self {
            endpoint: endpoint.into(),
            filters,
            max_pages,
            credential,
            rate_limit,
            binding,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<Binding>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: ReceiptVersion,
    request: SearchRequest,
    pages: Vec<PageReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totals: Option<(u32, u64)>,
}

#[derive(Debug, Serialize, Deserialize)]
enum ReceiptVersion {
    #[serde(rename = "canon.openfigi.search_receipt.v1")]
    V1,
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
    if page.next.as_ref().is_some_and(|cursor| {
        cursor.trim().is_empty() || cursor.contains("://") || cursor.starts_with("//")
    }) {
        return Err("OpenFIGI search returned an invalid cursor".into());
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
    let mut candidate_sets = Vec::new();
    for query in queries {
        let request = SearchRequest {
            endpoint: options.endpoint.clone(),
            query: query.clone(),
            filters: options.filters.clone(),
            max_pages: options.max_pages,
            binding: options.binding.clone(),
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
                let limits = request
                    .binding
                    .as_ref()
                    .map(|b| b.limits.clone())
                    .unwrap_or(Limits {
                        max_pages: request.max_pages,
                        max_bytes: request.max_pages as u64 * MAX_RESPONSE_BYTES,
                        max_calls: request.max_pages as u32 * 3,
                        deadline_ms: 3_600_000,
                    });
                let mut capture = Capture::begin(
                    &cache,
                    &request_digest,
                    &source_origin(&request.endpoint),
                    limits,
                    options.rate_limit.delay_ms,
                )?;
                match fs::read(&receipt_path) {
                    Ok(bytes) => bytes,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        let receipt = acquire(request.clone(), options, &cache, &mut capture)?;
                        publish_receipt(&receipt_path, &receipt)?
                    }
                    Err(error) => return Err(error.into()),
                }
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

fn source_origin(endpoint: &str) -> String {
    let (scheme, rest) = endpoint.split_once("://").expect("validated endpoint");
    let authority = rest
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let default = if scheme == "https" { 443 } else { 80 };
    if let Some((host, port)) = authority.rsplit_once(':')
        && let Ok(port) = port.parse::<u16>()
    {
        if port == default {
            return format!("{scheme}://{host}");
        }
        return format!("{scheme}://{host}:{port}");
    }
    format!("{scheme}://{authority}")
}

fn verified_page(cache: &ContentCache, page: &PageReceipt) -> Result<Vec<u8>, Box<dyn Error>> {
    if chrono::DateTime::parse_from_rfc3339(&page.queried_utc).is_err() {
        return Err("OpenFIGI cache receipt has an invalid capture time".into());
    }
    if !page.response_sha256.starts_with("sha256:") {
        return Err("OpenFIGI cache receipt requires a SHA-256 response digest".into());
    }
    let raw = cache
        .get_blob(&page.response_sha256)?
        .ok_or("OpenFIGI cache receipt references a missing response")?;
    if page
        .response_bytes
        .is_some_and(|len| len != raw.len() as u64)
        || raw.len() as u64 > MAX_RESPONSE_BYTES
    {
        return Err("invalid OpenFIGI response size".into());
    }
    Ok(raw)
}

fn acquire(
    request: SearchRequest,
    options: &SearchOptions,
    cache: &ContentCache,
    capture: &mut Capture<'_>,
) -> Result<Receipt, Box<dyn Error>> {
    let mut next = None;
    let mut seen = BTreeSet::new();
    let mut resumed_bytes = 0_u64;
    for (i, page) in capture.pages().iter().enumerate() {
        if page.start != next || (i > 0 && next.is_none()) {
            return Err("broken OpenFIGI checkpoint chain".into());
        }
        let raw = verified_page(cache, page)?;
        resumed_bytes += raw.len() as u64;
        if page.response_bytes.is_none() || resumed_bytes > capture.totals().1 {
            return Err("invalid OpenFIGI checkpoint page".into());
        }
        ensure_no_credential(&raw, options.credential.as_deref())?;
        next = read_page(&raw)?.1;
        if next
            .as_ref()
            .is_some_and(|cursor| !seen.insert(cursor.clone()))
        {
            return Err("OpenFIGI search repeated a pagination cursor".into());
        }
    }
    while capture.pages().len() < request.max_pages
        && (capture.pages().is_empty() || next.is_some())
    {
        let start = next.take();
        let mut body = serde_json::to_value(&request.filters)?;
        body["query"] = json!(request.query);
        if let Some(cursor) = &start {
            body["start"] = json!(cursor);
        }
        let raw = capture.read(
            |timeout| {
                let agent = openfigi_agent_builder()
                    .redirects(0)
                    .timeout_connect(timeout.min(std::time::Duration::from_secs(10)))
                    .build();
                let mut post = agent
                    .post(&request.endpoint)
                    .timeout(timeout)
                    .set("Content-Type", "application/json")
                    .set("Accept", "application/json");
                if let Some(secret) = &options.credential {
                    post = post.set("X-OPENFIGI-APIKEY", secret);
                }
                post.send_json(body.clone()).map_err(Box::new)
            },
            MAX_RESPONSE_BYTES,
            options.credential.as_deref(),
        )?;
        ensure_no_credential(&raw, options.credential.as_deref())?;
        let (_, cursor) = read_page(&raw)?;
        if cursor
            .as_ref()
            .is_some_and(|value| !seen.insert(value.clone()))
        {
            return Err("OpenFIGI search repeated a pagination cursor".into());
        }
        capture.accept(start, &raw)?;
        next = cursor;
        if next.is_none() {
            break;
        }
    }
    let mut pages = capture.pages().to_vec();
    if request.binding.is_none() {
        for page in &mut pages {
            page.response_bytes = None;
        }
    }
    Ok(Receipt {
        version: ReceiptVersion::V1,
        totals: request.binding.as_ref().map(|_| capture.totals()),
        request,
        pages,
    })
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
    let mut total_bytes = 0;
    for (index, page) in receipt.pages.iter().enumerate() {
        if page.validator != receipt.pages[0].validator {
            return Err("OpenFIGI cache receipt changed its validator".into());
        }
        if page.start != next || (index > 0 && next.is_none()) {
            return Err("OpenFIGI cache receipt has a broken pagination chain".into());
        }
        let raw = verified_page(cache, page)?;
        total_bytes += raw.len() as u64;
        if receipt.request.binding.as_ref().is_some_and(|b| {
            total_bytes > b.limits.max_bytes || receipt.pages.len() > b.limits.max_calls as usize
        }) {
            return Err("OpenFIGI cached response exceeds bound limits".into());
        }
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
    if let Some(binding) = &receipt.request.binding {
        let (calls, bytes) = receipt
            .totals
            .ok_or("missing OpenFIGI capture accounting")?;
        if calls < receipt.pages.len() as u32
            || calls > binding.limits.max_calls
            || bytes < total_bytes
            || bytes > binding.limits.max_bytes
            || receipt
                .pages
                .iter()
                .any(|page| page.response_bytes.is_none())
        {
            return Err("OpenFIGI capture accounting mismatch".into());
        }
    }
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
