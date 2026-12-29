//! Explicit import of a bounded result from a configured Data MCP client.
//! The input template describes the approved projection, not a data source.
#![forbid(unsafe_code)]
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const TOOL: &str = "edgar_data.fetch_result";
const PROTOCOL: &str = "2025-06-18";

#[derive(Parser)]
struct Cli {
    #[arg(long)]
    canon: PathBuf,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    template: Option<PathBuf>,
    #[arg(long)]
    request: Option<PathBuf>,
    #[arg(long, conflicts_with = "replay")]
    acquire: bool,
    #[arg(long)]
    replay: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    endpoint: String,
    handle: String,
    query_id: String,
    revision: String,
    origin: String,
    scope: String,
    as_of: String,
    columns: Vec<String>,
    page_size: usize,
    max_rows: usize,
    max_bytes: usize,
    max_calls: usize,
}

fn sha(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
fn digest(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes))
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("input too large".into());
    }
    Ok(bytes)
}
fn json_file(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&read(path)?)?)
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "missing declared value".into())
}

impl Request {
    fn validate(&self, template: &Value, profile: &Value) -> Result<Url> {
        let endpoint = Url::parse(&self.endpoint)?;
        let local = endpoint.scheme() == "http"
            && matches!(endpoint.host_str(), Some("127.0.0.1" | "[::1]"));
        if !(local || endpoint.scheme() == "https")
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || self.handle.is_empty()
            || self.handle.len() > 256
            || self.handle.chars().any(char::is_control)
            || self.query_id.len() != 36
            || !self
                .query_id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() || c == b'-')
            || self.revision.trim().is_empty()
            || self.origin.trim().is_empty()
            || self.scope != template["scope"]
            || self.as_of != template["as_of"]
            || template["version"] != "canon.provider.input.v1"
            || template["complete"] != true
            || template["grain"] != "organisation"
            || profile["scope"] != self.scope
            || profile["as_of"] != self.as_of
            || profile["version"] != template["profile_version"]
            || profile["package_bindings"] != template["package_bindings"]
            || self.columns.is_empty()
            || self.columns.len() > 32
            || self.columns.iter().any(|c| c.trim().is_empty())
            || self.columns.iter().collect::<BTreeSet<_>>().len() != self.columns.len()
            || !(1..=1000).contains(&self.page_size)
            || !(1..=10000).contains(&self.max_rows)
            || !(1..=16 * 1024 * 1024).contains(&self.max_bytes)
            || !(4..=128).contains(&self.max_calls)
        {
            return Err("invalid import configuration".into());
        }
        let projection = &profile["projection"];
        let required = [
            "record_id",
            "as_of",
            "identifier_namespace",
            "identifier_value",
            "veto",
            text(projection, "match_field")?,
            text(projection, "surface_field")?,
        ];
        if required
            .iter()
            .any(|key| !self.columns.iter().any(|v| v == key))
            || self
                .columns
                .iter()
                .any(|key| matches!(key.as_str(), "value" | "operation" | "native_id"))
        {
            return Err("incompatible source fields".into());
        }
        Ok(endpoint)
    }
}

struct Client<'a> {
    endpoint: Url,
    request: &'a Request,
    session: Option<String>,
    protocol: &'static str,
    token: Option<String>,
    calls: usize,
    bytes: usize,
}

impl Client<'_> {
    fn call(&mut self, method: &str, params: Value) -> Result<(Value, Vec<u8>)> {
        if self.calls >= self.request.max_calls || self.bytes >= self.request.max_bytes {
            return Err("import budget exhausted".into());
        }
        self.calls += 1;
        let mut command = json!({"jsonrpc":"2.0","method":method,"params":params});
        let notify = method == "notifications/initialized";
        if !notify {
            command["id"] = json!(self.calls);
        }
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(Duration::from_secs(15))
            .build();
        let mut post = agent
            .post(self.endpoint.as_str())
            .set("Content-Type", "application/json")
            .set("Accept", "application/json, text/event-stream")
            .set("MCP-Protocol-Version", self.protocol);
        if let Some(session) = &self.session {
            post = post.set("Mcp-Session-Id", session);
        }
        if let Some(token) = &self.token {
            post = post.set("Authorization", &format!("Bearer {token}"));
        }
        let response = post.send_json(command).map_err(|_| "MCP request refused")?;
        if method == "initialize" {
            self.session = response.header("Mcp-Session-Id").map(str::to_owned);
        }
        if notify && matches!(response.status(), 202 | 204) {
            return Ok((Value::Null, Vec::new()));
        }
        if response.status() != 200 {
            return Err("unexpected MCP response status".into());
        }
        let remaining = self.request.max_bytes - self.bytes;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(remaining as u64 + 1)
            .read_to_end(&mut bytes)?;
        self.bytes += bytes.len();
        if self.bytes > self.request.max_bytes {
            return Err("MCP byte limit exceeded".into());
        }
        if notify && bytes.is_empty() {
            return Ok((Value::Null, bytes));
        }
        let message: Value =
            serde_json::from_slice(&bytes).map_err(|_| "MCP response is not JSON")?;
        if message["jsonrpc"] != "2.0"
            || message["id"] != self.calls
            || message.get("error").is_some()
            || !message["result"].is_object()
            || message["result"]["isError"] == true
        {
            return Err("MCP refused or returned an incompatible result".into());
        }
        Ok((message["result"].clone(), bytes))
    }

    fn connect(&mut self) -> Result<()> {
        let (info,_)=self.call("initialize",json!({"protocolVersion":PROTOCOL,"capabilities":{},"clientInfo":{"name":"canon-provider-import","version":env!("CARGO_PKG_VERSION")}}))?;
        self.protocol = match info["protocolVersion"].as_str() {
            Some(PROTOCOL) => PROTOCOL,
            Some("2025-03-26") => "2025-03-26",
            _ => return Err("unsupported MCP version".into()),
        };
        self.call("notifications/initialized", json!({}))?;
        let (tools, _) = self.call("tools/list", json!({}))?;
        let catalog = tools["tools"].as_array().ok_or("missing tool catalog")?;
        let matches: Vec<_> = catalog.iter().filter(|tool| tool["name"] == TOOL).collect();
        let [tool] = matches.as_slice() else {
            return Err("unsupported MCP capability".into());
        };
        let schema = &tool["inputSchema"];
        let fields = &schema["properties"];
        if schema["type"] != "object"
            || fields["result_handle"]["type"] != "string"
            || fields["offset"]["type"] != "integer"
            || fields["limit"]["type"] != "integer"
            || schema["required"].as_array().is_some_and(|names| {
                names
                    .iter()
                    .any(|v| !matches!(v.as_str(), Some("offset" | "limit" | "result_handle")))
            })
        {
            return Err("incompatible MCP capability".into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct Receipt {
    request_sha256: String,
    response_sha256: String,
    source_path: String,
    offset: usize,
    count: usize,
    total: usize,
    source_sha256: String,
}

fn project(binary: &Path, base: &Path) -> Result<Value> {
    let result = Command::new(binary)
        .current_dir(base)
        .env_clear()
        .env("HOME", base)
        .args([
            "registry",
            "search-evidence",
            "--source",
            "frozen",
            "--input-manifest",
            "input.json",
            "--profile",
            "profile.yaml",
            "--observations",
            "filings.jsonl",
            "--emit",
            "json",
        ])
        .output()?;
    if !result.status.success() {
        return Err("Canon rejected the offline cut".into());
    }
    let report: Value = serde_json::from_slice(&result.stdout)?;
    if report["version"] != "canon.provider.search_evidence.v1" {
        return Err("unexpected Canon report".into());
    }
    Ok(report)
}

fn run(args: Cli) -> Result<Value> {
    if !args.canon.is_absolute() || !args.canon.is_file() {
        return Err("select an installed public Canon binary".into());
    }
    if args.replay {
        let manifest = read(&args.output.join("input.json"))?;
        let mut receipt = json_file(&args.output.join("receipt.json"))?;
        let seal = receipt
            .as_object_mut()
            .ok_or("invalid receipt")?
            .remove("seal");
        let header: Value = serde_json::from_slice(&manifest)?;
        if header["source_manifest"]["source_revision"] != receipt["plan"]["revision"]
            || header["origin_ids"] != json!([receipt["plan"]["origin"]])
            || receipt["manifest"] != digest(&manifest)
            || receipt["filings"] != digest(&read(&args.output.join("filings.jsonl"))?)
            || seal != Some(json!(digest(&serde_json::to_vec(&receipt)?)))
        {
            return Err("offline receipt mismatch".into());
        }
        let evidence = project(&args.canon, &args.output)?;
        if receipt["report"] != digest(&serde_json::to_vec(&evidence)?) {
            return Err("offline receipt mismatch".into());
        }
        return Ok(
            json!({"calls":0,"selected":evidence["selected"],"withheld":evidence["withheld"]}),
        );
    }
    let template = args.template.as_deref().ok_or("missing template")?;
    let request: Request =
        serde_json::from_slice(&read(args.request.as_deref().ok_or("missing request")?)?)?;
    let mut manifest = json_file(&template.join("input.json"))?;
    let profile = read(&template.join("profile.yaml"))?;
    let policy: Value = serde_json::from_slice(&profile)?;
    let endpoint = request.validate(&manifest, &policy)?;
    if manifest["profile_blake3"] != digest(&profile) {
        return Err("changed provider profile".into());
    }
    let filings = read(&template.join("filings.jsonl"))?;
    let plan = json!({"tool":TOOL,"fields":["result_handle","limit","offset"],"scope":request.scope,"as_of":request.as_of,
        "origin":request.origin,"max_rows":request.max_rows,"max_calls":request.max_calls,"max_bytes":request.max_bytes,
        "page_size":request.page_size,"revision":request.revision});
    if !args.acquire {
        return Ok(plan);
    }
    eprintln!(
        "{}",
        json!({"tool":TOOL,"fields":plan["fields"],"max_rows":request.max_rows,
        "max_calls":request.max_calls,"max_bytes":request.max_bytes,"page_size":request.page_size})
    );
    let token = std::env::var("CANON_PROVIDER_IMPORT_TOKEN").ok();
    if token.is_some() && endpoint.scheme() != "https" {
        return Err("credentials require HTTPS".into());
    }
    if args.output.try_exists()? {
        return Err("output directory already exists".into());
    }
    let name = args.output.file_name().ok_or("invalid output path")?;
    let stage = args.output.with_file_name(format!(
        ".{}.{}.pending",
        name.to_string_lossy(),
        std::process::id()
    ));
    fs::create_dir(&stage)?;
    let mut client = Client {
        endpoint,
        request: &request,
        session: None,
        protocol: PROTOCOL,
        token,
        calls: 0,
        bytes: 0,
    };
    client.connect()?;
    let mut offset = 0usize;
    let mut expected = None;
    let mut pages = Vec::new();
    let mut files = Vec::new();
    let mut receipts = Vec::new();
    let mut facts = Vec::new();
    let mut ids = BTreeSet::new();
    let mut payloads = BTreeSet::new();
    loop {
        let limit = request.page_size.min(request.max_rows - offset);
        if limit == 0 {
            return Err("row bound exhausted".into());
        }
        let arguments = json!({"result_handle":request.handle,"offset":offset,"limit":limit});
        let (result, wire) =
            client.call("tools/call", json!({"name":TOOL,"arguments":arguments}))?;
        let body = &result["structuredContent"]["result"];
        let sources = result
            .pointer("/_meta/cmdrvl.com~1admissibility/sources")
            .and_then(Value::as_array)
            .ok_or("missing MCP provenance")?;
        let id = format!("snowflake:query_id={}", request.query_id);
        if sources.iter().filter(|item| item["ref"] == id).count() != 1
            || result["structuredContent"]["admissibility"]["standard_version"] != "1.0"
            || body["ok"] != true
            || body["columns"] != json!(request.columns)
            || body
                .get("revision")
                .is_some_and(|value| value != &request.revision)
            || body
                .get("result_handle")
                .is_some_and(|value| value != &request.handle)
            || body["truncated"] == true
            || body["capped"] == true
        {
            return Err("wrong execution, schema or incomplete page".into());
        }
        let rows = body["rows"].as_array().ok_or("missing MCP rows")?;
        let page = &body["page"];
        let total = usize::try_from(page["total_rows"].as_u64().ok_or("missing row total")?)?;
        let end = offset + rows.len();
        if rows.is_empty()
            || rows.len() > limit
            || end > total
            || total > request.max_rows
            || expected.is_some_and(|n| n != total)
            || page["offset"] != offset
            || body["row_count"] != rows.len()
            || body["complete"] != (end == total)
            || page["next_offset"]
                != if end == total {
                    Value::Null
                } else {
                    json!(end)
                }
        {
            return Err("invalid or incomplete MCP continuation".into());
        }
        expected = Some(total);
        let source_path = format!("page-{}.jsonl", pages.len() + 1);
        let mut records = Vec::new();
        let mut fields = Vec::new();
        for row in rows {
            let cells = row
                .as_array()
                .filter(|cells| cells.len() == request.columns.len())
                .ok_or("invalid row width")?;
            let values: BTreeMap<_, _> = request
                .columns
                .iter()
                .zip(cells)
                .map(|(key, value)| {
                    value
                        .as_str()
                        .map(|v| (key.clone(), v.to_owned()))
                        .ok_or("nontext field")
                })
                .collect::<std::result::Result<_, _>>()?;
            if !ids.insert(values["record_id"].clone())
                || values["as_of"] != request.as_of
                || values["identifier_namespace"] != policy["projection"]["namespace"]
                || !matches!(values["veto"].as_str(), "true" | "false")
            {
                return Err("duplicate or incompatible record".into());
            }
            serde_json::to_writer(&mut records, &values)?;
            records.push(b'\n');
            fields.push(values);
        }
        if !payloads.insert(sha(&records)) {
            return Err("duplicate MCP page".into());
        }
        let source_digest = digest(&records);
        for (i, mut fields) in fields.into_iter().enumerate() {
            fields.insert("value".into(), fields["identifier_value"].clone());
            let fact = json!({"fact_key":fields["record_id"],"fact_schema":manifest["provider_manifest"]["mapping"]["fact_schema"],
                "fields":fields,"source_digest":source_digest,"locator":{"source_path":source_path,"record_ordinal":i+1,"line_number":i+1,"field_path":"identifier_value"}});
            serde_json::to_writer(&mut facts, &fact)?;
            facts.push(b'\n');
        }
        let request_sha256 = sha(&serde_json::to_vec(&arguments)?);
        let source_sha256 = sha(&records);
        files.push(json!({"path":source_path,"media_type":"application/x-ndjson","bytes":records.len(),"content_digest":source_digest}));
        pages.push(json!({"source_path":source_path,"request_sha256":request_sha256,"response_sha256":source_sha256}));
        receipts.push(Receipt {
            request_sha256,
            response_sha256: sha(&wire),
            source_path: source_path.clone(),
            offset,
            count: rows.len(),
            total,
            source_sha256,
        });
        fs::write(stage.join(source_path), records)?;
        offset = end;
        if end == total {
            break;
        }
    }
    manifest["source_manifest"]["files"] = json!(files);
    manifest["source_manifest"]["source_revision"] = json!(request.revision);
    manifest["origin_ids"] = json!([request.origin]);
    manifest["pages"] = json!(pages);
    manifest["parts"] = json!([{"path":"facts.jsonl","records":offset,"bytes":facts.len(),"content_digest":digest(&facts)}]);
    let input = serde_json::to_vec(&manifest)?;
    for (name, bytes) in [
        ("input.json", &input),
        ("profile.yaml", &profile),
        ("filings.jsonl", &filings),
        ("facts.jsonl", &facts),
    ] {
        fs::write(stage.join(name), bytes)?;
    }
    let evidence = project(&args.canon, &stage)?;
    let mut receipt = json!({"plan":plan,"calls":client.calls,"bytes":client.bytes,"rows":offset,"pages":receipts,
        "protocol":client.protocol,"filings":digest(&filings),
        "manifest":digest(&input),"report":digest(&serde_json::to_vec(&evidence)?)});
    receipt["seal"] = json!(digest(&serde_json::to_vec(&receipt)?));
    fs::write(stage.join("receipt.json"), serde_json::to_vec(&receipt)?)?;
    fs::rename(stage, &args.output)?;
    Ok(
        json!({"calls":client.calls,"rows":offset,"selected":evidence["selected"],"withheld":evidence["withheld"],
        "next":"registry search-evidence --source frozen --input-manifest input.json --profile profile.yaml --observations filings.jsonl"}),
    )
}

fn main() {
    match run(Cli::parse()) {
        Ok(value) => println!("{value}"),
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "import refused: {error}");
            std::process::exit(2);
        }
    }
}
