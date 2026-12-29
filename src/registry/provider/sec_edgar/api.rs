//! Explicit SEC directory and submissions capture. Only complete shortlists
//! are admissible; contacting the provider is confined to registry search.
use super::super::capture::{Get, GetReceipt, Limits, Page};
use super::{
    MAX_INDEX, MAX_MEMBER, ProviderOption, ProviderSchema, SNAPSHOT_VERSION, Shortlist, Submission,
    cik, fact, hash_bytes, profile,
};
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
const VERSION: &str = "canon.sec_edgar.api.v1";
const DIRECTORY: &str = "https://www.sec.gov";
const SUBMISSIONS: &str = "https://data.sec.gov";
const INDEX: [&str; 2] = [
    "/files/company_tickers_exchange.json",
    "/Archives/edgar/cik-lookup-data.txt",
];

pub(super) fn options(schema: &mut ProviderSchema) {
    for (key, default, description) in [
        (
            "profile",
            None,
            "Local match profile binding the requested scope and as-of date.",
        ),
        ("revision", None, "Explicit capture revision."),
        (
            "base_url",
            None,
            "Numeric loopback twin origin for the two SEC hosts.",
        ),
        (
            "user_agent",
            None,
            "Descriptive organisation and contact email. Required for acquisition only.",
        ),
        (
            "previous",
            None,
            "Prior verified snapshot manifest for conditional directory refresh.",
        ),
        (
            "query",
            Some("auto"),
            "Resolve CIKs, exact names and tickers into one deduplicated shortlist.",
        ),
        (
            "max_candidates",
            Some("50"),
            "Maximum distinct submissions in the entire shortlist.",
        ),
        ("max_calls", Some("120"), "Total calls including retries."),
        (
            "max_bytes",
            Some("134217728"),
            "Total response bytes including failed transfers.",
        ),
        (
            "deadline_ms",
            Some("300000"),
            "Wall time including retry and cooldown delays.",
        ),
    ] {
        let enum_values = if key == "query" {
            ["auto", "cik", "name", "ticker"]
                .map(str::to_owned)
                .to_vec()
        } else {
            vec![]
        };
        let value_type = if key == "query" {
            "enum"
        } else if default.is_some() {
            "integer"
        } else {
            "string"
        };
        schema.options.push(ProviderOption {
            key: key.into(),
            value_type: value_type.into(),
            required: false,
            secret: key == "user_agent",
            description: description.into(),
            enum_values,
            env_fallback: (key == "user_agent").then(|| "SEC_EDGAR_USER_AGENT".into()),
            default: default.map(str::to_owned),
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
    revision: String,
    scope: String,
    as_of: String,
    profile_blake3: String,
    directory: String,
    submissions: String,
    query: String,
    seeds: Vec<String>,
    max_candidates: usize,
    delay_ms: u64,
    limits: Limits,
    previous: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    request: Request,
    wire: GetReceipt,
    wire_sha256: String,
    coverage: Vec<Value>,
}

impl Receipt {
    pub(super) fn submission(&self, member: &str) -> Option<&Page> {
        self.wire.pages.iter().find(|page| {
            page.start
                .as_deref()
                .is_some_and(|url| url.ends_with(member))
        })
    }
}

impl Request {
    fn new(
        seeds: &[String],
        config: &BTreeMap<String, String>,
        delay: Option<u64>,
        previous: Option<String>,
    ) -> Result<Self> {
        let schema = super::schema();
        for (key, value) in config {
            if key == "snapshot"
                || value.trim().is_empty()
                || !schema.options.iter().any(|o| o.key == *key)
            {
                return Err("unknown or blank SEC capture option".into());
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
                .ok_or_else(|| format!("SEC capture requires {key}").into())
        };
        let number = |key: &str| -> Result<u64> { Ok(option(key)?.parse()?) };
        let (profile, profile_blake3) = profile(Path::new(&option("profile")?))?;
        let query = option("query")?;
        let mut keys = BTreeSet::new();
        for seed in seeds {
            let key = if query == "cik"
                || (query == "auto" && seed.bytes().all(|b| b.is_ascii_digit()))
            {
                cik(seed)?
            } else {
                seed.trim().to_owned()
            };
            keys.insert(key);
        }
        let request = Self {
            version: VERSION.into(),
            method: "GET".into(),
            revision: option("revision")?,
            scope: profile.scope,
            as_of: profile.as_of,
            profile_blake3,
            query,
            seeds: keys.into_iter().collect(),
            directory: config
                .get("base_url")
                .cloned()
                .unwrap_or_else(|| DIRECTORY.into()),
            submissions: config
                .get("base_url")
                .cloned()
                .unwrap_or_else(|| SUBMISSIONS.into()),
            max_candidates: number("max_candidates")?.try_into()?,
            delay_ms: delay.unwrap_or(150),
            limits: Limits {
                max_pages: 1002,
                max_calls: number("max_calls")?.try_into()?,
                max_bytes: number("max_bytes")?,
                deadline_ms: number("deadline_ms")?,
            },
            previous,
        };
        request.validate()?;
        Ok(request)
    }

    fn validate(&self) -> Result<()> {
        let root = Url::parse(&self.directory)?;
        let twin = root.scheme() == "http"
            && matches!(root.host_str(), Some("127.0.0.1" | "[::1]"))
            && self.submissions == self.directory
            && root.path() == "/"
            && root.origin().ascii_serialization() == self.directory
            && root.username().is_empty()
            && root.password().is_none()
            && root.query().is_none()
            && root.fragment().is_none();
        if !twin && (self.directory != DIRECTORY || self.submissions != SUBMISSIONS) {
            return Err("invalid SEC origins".into());
        }
        if self.version != VERSION
            || self.method != "GET"
            || self.revision.is_empty()
            || self.revision.len() > 100
            || !self
                .revision
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            || !matches!(self.query.as_str(), "auto" | "name" | "ticker" | "cik")
            || !(1..=1000).contains(&self.max_candidates)
            || !(101..=60_000).contains(&self.delay_ms)
            || self.seeds.is_empty()
            || self.seeds.len() > 1000
            || self.seeds.windows(2).any(|pair| pair[0] >= pair[1])
            || self
                .seeds
                .iter()
                .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
            || self.limits.max_pages != 1002
            || !(1..=3000).contains(&self.limits.max_calls)
            || !(1..=512 * 1024 * 1024).contains(&self.limits.max_bytes)
            || !(1..=3_600_000).contains(&self.limits.deadline_ms)
        {
            return Err("invalid SEC capture options or seed set".into());
        }
        Ok(())
    }
    fn digest(&self) -> Result<String> {
        Ok(sha256_digest(&serde_json::to_vec(self)?))
    }
    fn shortlist(&self, index: &Shortlist) -> Result<(BTreeSet<String>, Vec<Value>)> {
        let mut candidates = BTreeSet::new();
        let mut coverage = Vec::new();
        for seed in &self.seeds {
            let mut matches = BTreeSet::new();
            let numeric = self.query == "cik"
                || (self.query == "auto" && seed.bytes().all(|b| b.is_ascii_digit()));
            if numeric {
                let id = cik(seed)?;
                if index.ids.contains(&id) {
                    matches.insert(id);
                }
            } else {
                if self.query != "ticker"
                    && let Some(ids) = index.names.get(seed)
                {
                    matches.extend(ids.iter().cloned());
                }
                if self.query != "name" {
                    for ((ticker, _), ids) in &index.tickers {
                        if ticker == seed {
                            matches.extend(ids.iter().cloned());
                        }
                    }
                }
            }
            candidates.extend(matches.iter().cloned());
            coverage
                .push(json!({"query":seed,"ciks":matches,"count":matches.len(),"complete":true}));
        }
        Ok((candidates, coverage))
    }
}

fn contact(config: &BTreeMap<String, String>) -> Result<String> {
    let value = config
        .get("user_agent")
        .cloned()
        .or_else(|| std::env::var("SEC_EDGAR_USER_AGENT").ok())
        .ok_or("SEC EDGAR requires a descriptive user agent and contact email")?;
    let (org, email) = value
        .trim()
        .rsplit_once(' ')
        .ok_or("SEC EDGAR requires an organisation and contact email")?;
    let (user, domain) = email.split_once('@').ok_or("invalid SEC contact")?;
    if !value.is_ascii()
        || value.len() > 256
        || value.chars().any(char::is_control)
        || org.trim().is_empty()
        || user.is_empty()
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains('@')
    {
        return Err("invalid SEC contact".into());
    }
    Ok(value)
}

fn previous(path: &Path, request: &Request) -> Result<Vec<Page>> {
    let raw = super::frozen::bounded_bytes(path)?;
    let source: super::Local = serde_json::from_slice(&raw)?;
    let receipt = source
        .capture
        .ok_or("previous SEC capture missing receipt")?;
    verify(path, &raw, &receipt)?;
    if receipt.request.directory != request.directory
        || receipt.request.submissions != request.submissions
        || receipt.request.scope != request.scope
        || receipt.request.revision == request.revision
    {
        return Err("incompatible SEC directory refresh".into());
    }
    Ok(receipt.wire.pages[..2].to_vec())
}

type Files = BTreeMap<String, Vec<u8>>;
struct Batch {
    files: Files,
    coverage: Vec<Value>,
    ciks: BTreeSet<String>,
}

impl Batch {
    fn read(
        request: &Request,
        get: &mut Get<'_>,
        agent: Option<&str>,
        prior: Option<(&Path, &[Page])>,
    ) -> Result<Self> {
        request.validate()?;
        let mut files = Files::new();
        let mut indexes: Vec<Vec<u8>> = Vec::new();
        for (i, path) in INDEX.iter().enumerate() {
            let url = Url::parse(&format!("{}{path}", request.directory))?;
            let prior = prior.map(|(root, pages)| (root, &pages[i]));
            let raw = get.directory(&url, MAX_INDEX, agent, prior)?;
            if i == 0 {
                Shortlist::read(&raw, b"")?;
            } else {
                Shortlist::read(&indexes[0], &raw)?;
            }
            get.admit(&url, &raw)?;
            indexes.push(raw);
        }
        let index = Shortlist::read(&indexes[0], &indexes[1])?;
        let (ciks, coverage) = request.shortlist(&index)?;
        if ciks.len() > request.max_candidates {
            return Err(format!("SEC shortlist truncated: {} distinct CIKs exceed max_candidates={}; no submissions admitted",ciks.len(),request.max_candidates).into());
        }
        for (path, raw) in INDEX.into_iter().zip(indexes) {
            files.insert(format!("index/{}", path.rsplit('/').next().unwrap()), raw);
        }
        for cik in &ciks {
            let name = format!("CIK{cik:0>10}.json");
            let url = Url::parse(&format!("{}/submissions/{name}", request.submissions))?;
            let raw = get.page(&url, false, MAX_MEMBER, agent)?;
            let item: Submission =
                serde_json::from_slice(&raw).map_err(|_| "invalid SEC submissions response")?;
            let path = format!("submissions/{name}");
            fact(item, cik, &path, 1, &hash_bytes(&raw), &index)?;
            get.admit(&url, &raw)?;
            files.insert(path, raw);
        }
        Ok(Self {
            files,
            coverage,
            ciks,
        })
    }

    fn manifest(&self, request: &Request, wire: GetReceipt) -> Result<Vec<u8>> {
        let pins: BTreeMap<_, _> = self
            .files
            .iter()
            .map(|(path, bytes)| (path, hash_bytes(bytes)))
            .collect();
        let receipt = Receipt {
            request: request.clone(),
            wire_sha256: sha256_digest(&serde_json::to_vec(&wire)?),
            wire,
            coverage: self.coverage.clone(),
        };
        let bytes = serde_json::to_vec(
            &json!({"version":SNAPSHOT_VERSION,"scope":request.scope,"as_of":request.as_of,
            "profile_blake3":request.profile_blake3,"origin_ids":["sec-edgar"],"index_dir":"index","submissions_dir":"submissions",
            "ciks":self.ciks,"files":pins,"capture":receipt}),
        )?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("SEC receipt too large".into());
        }
        Ok(bytes)
    }
}

pub(super) fn verify(path: &Path, raw: &[u8], receipt: &Receipt) -> Result<()> {
    let request = &receipt.request;
    let root = path.parent().ok_or("missing SEC snapshot directory")?;
    let cache = ContentCache::read_only(root);
    if receipt.wire_sha256 != sha256_digest(&serde_json::to_vec(&receipt.wire)?) {
        return Err("SEC receipt digest mismatch".into());
    }
    let mut get = Get::replay(&cache, &receipt.wire, &request.digest()?, &request.limits)?;
    let batch = Batch::read(request, &mut get, None, None)?;
    if batch.manifest(request, get.finish()?)? != raw {
        return Err("SEC snapshot does not match the request".into());
    }
    for (file, bytes) in batch.files {
        if fs::read(root.join(file))? != bytes {
            return Err("SEC snapshot file changed".into());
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
    let previous_path = config.get("previous").map(Path::new);
    let prior_pin = previous_path
        .map(|p| super::frozen::bounded_bytes(p).map(|bytes| hash_bytes(&bytes)))
        .transpose()?;
    let request = Request::new(seeds, config, delay, prior_pin)?;
    let digest = request.digest()?;
    let root = base.join("sec-edgar").join(&digest[7..]);
    let path = root.join("input.json");
    let cache = ContentCache::new(&root);
    if !path.try_exists()? && !replay {
        let agent = contact(config)?;
        let prior = previous_path
            .map(|path| previous(path, &request))
            .transpose()?;
        let prior = previous_path
            .zip(prior.as_deref())
            .map(|(path, pages)| (path.parent().unwrap_or(Path::new(".")), pages));
        let mut get = Get::begin(
            &cache,
            base,
            &digest,
            "sec-edgar",
            request.limits.clone(),
            request.delay_ms,
        )?;
        if !path.try_exists()? {
            let batch = Batch::read(&request, &mut get, Some(&agent), prior)?;
            let raw = batch.manifest(&request, get.finish()?)?;
            for (name, bytes) in batch.files {
                let file = root.join(name);
                fs::create_dir_all(file.parent().unwrap())?;
                super::super::capture::write_state(&file, &bytes)?;
            }
            super::super::capture::write_state(&path, &raw)?;
        }
    }
    let bytes = super::frozen::bounded_bytes(&path)?;
    let local: super::Local = serde_json::from_slice(&bytes)?;
    let receipt = local.capture.ok_or("missing SEC receipt")?;
    if receipt.request.digest()? != digest {
        return Err("SEC request pin mismatch".into());
    }
    verify(&path, &bytes, &receipt)?;
    Ok(
        json!({"version":VERSION,"manifest":path,"manifest_blake3":hash_bytes(&bytes),"request_sha256":digest,
        "coverage":receipt.coverage,"calls":receipt.wire.calls,"bytes":receipt.wire.bytes,"pages":receipt.wire.pages}),
    )
}
