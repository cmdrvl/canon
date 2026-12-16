//! Agent-discoverable registry build provider catalog and schemas.
//!
//! These tests exercise `canon registry providers` and
//! `canon registry provider-schema`, and guard the embedded operator.json
//! provider catalog against drift from the live CLI output. They never contact
//! api.openfigi.com: the schema/catalog surfaces are deterministic and offline.

use assert_cmd::Command;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, thread, time::Duration};

/// The compiled operator manifest, the same bytes `canon --describe` emits.
const OPERATOR_JSON: &str = include_str!("../operator.json");

fn run_json(args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args(args)
        .output()
        .unwrap();
    let code = output.status.code().unwrap();
    let value = serde_json::from_slice(&output.stdout).expect("stdout is JSON");
    (code, value)
}

#[test]
fn registry_providers_lists_implemented_providers() {
    let (code, value) = run_json(&["registry", "providers", "--emit", "json"]);
    assert_eq!(code, 0);
    assert_eq!(value["version"], "canon_registry_providers.v0");
    let ids: Vec<&str> = value["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"mock"));
    assert!(ids.contains(&"openfigi"));
    assert!(ids.contains(&"openfigi-search"));
}

#[test]
fn search_schema_lists_filters_and_capture_options() {
    let (code, schema) = run_json(&["registry", "provider-schema", "openfigi-search"]);
    assert_eq!(code, 0);
    assert_eq!(schema["id"], "openfigi-search");
    assert!(schema.get("id_types").is_none());
    let options = schema["options"].as_array().unwrap();
    for key in [
        "marketSecDes",
        "currency",
        "securityType",
        "securityType2",
        "coupon",
        "maturity",
        "stateCode",
    ] {
        assert!(options.iter().any(|option| option["key"] == key), "{key}");
    }
    let page_limit = options
        .iter()
        .find(|option| option["key"] == "max_pages")
        .unwrap();
    assert_eq!(page_limit["default"], "10");
}

#[test]
fn openfigi_search_captures_pages_replays_and_marks_truncation() {
    let dir = tempfile::tempdir().unwrap();
    let seed = dir.path().join("seed.csv");
    fs::write(&seed, "name\nOCP CLO 2024-37\nOCP CLO 2024-37\n").unwrap();
    let first = r#"{"data":[{"figi":"BBG01OPEN001","securityType":"CF","securityType2":"LL"}],"next":"opaque-page-two"}"#;
    let second = r#"{"data":[{"figi":"BBG01OPEN002","securityType":"CF","securityType2":"LL"}]}"#;
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
    let served = thread::spawn(move || {
        let steps = [
            (None, 429, ""),
            (None, 200, first),
            (Some("opaque-page-two"), 200, second),
            (None, 200, first),
        ];
        for (cursor, status, body) in steps {
            let mut request = server
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            assert_eq!(request.method(), &tiny_http::Method::Post);
            assert_eq!(request.url(), "/v3/search");
            let auth = request
                .headers()
                .iter()
                .find(|header| header.field.equiv("X-OPENFIGI-APIKEY"))
                .unwrap();
            assert_eq!(auth.value.as_str(), "twin-only-credential");
            let mut buffer = String::new();
            request.as_reader().read_to_string(&mut buffer).unwrap();
            let actual: Value = serde_json::from_str(&buffer).unwrap();
            let mut expected =
                json!({"query":"OCP CLO 2024-37","marketSecDes":"Mtge","currency":"USD"});
            if let Some(cursor) = cursor {
                expected["start"] = json!(cursor);
            }
            assert_eq!(actual, expected);
            request
                .respond(
                    tiny_http::Response::from_string(body)
                        .with_status_code(tiny_http::StatusCode(status))
                        .with_header(tiny_http::Header::from_bytes("Retry-After", "0").unwrap()),
                )
                .unwrap();
        }
    });
    let run = |root: &std::path::Path, pages: &str, replay: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_canon"));
        command
            .args(["registry", "search", "--seed"])
            .arg(&seed)
            .args(["--seed-column", "name", "--cache"])
            .arg(root)
            .args([
                "--rate-limit-ms",
                "1",
                "--provider-config",
                &endpoint,
                "--provider-config",
                "marketSecDes=Mtge",
                "--provider-config",
                "currency=USD",
                "--provider-config",
                pages,
            ]);
        if replay {
            command.arg("--replay").env_remove("OPENFIGI_API_KEY");
        } else {
            command.env("OPENFIGI_API_KEY", "twin-only-credential");
        }
        command.output().unwrap()
    };
    let cache = dir.path().join("complete");
    let capture = run(&cache, "max_pages=2", false);
    assert!(capture.status.success(), "{capture:?}");
    let output: Value = serde_json::from_slice(&capture.stdout).unwrap();
    assert_eq!(output["candidate_sets"].as_array().unwrap().len(), 1);
    let set = &output["candidate_sets"][0];
    assert_eq!(set["status"], "complete");
    assert_eq!(set["truncated"], false);
    assert_eq!(set["candidates"].as_array().unwrap().len(), 2);
    assert_eq!(set["candidates"][1]["record"]["figi"], "BBG01OPEN002");
    let digest = canon::distribution::cache::sha256_digest(first.as_bytes());
    assert_eq!(set["page_receipts"][0]["response_sha256"], digest);
    assert_eq!(set["page_receipts"][1]["start"], "opaque-page-two");
    let raw_path = cache.join("oci/blobs/sha256").join(&digest[7..]);
    assert_eq!(fs::read(&raw_path).unwrap(), first.as_bytes());
    let receipt = fs::read_to_string(cache.join("openfigi-search").join(format!(
        "{}.json",
        &set["request_sha256"].as_str().unwrap()[7..]
    )))
    .unwrap();
    assert!(!receipt.contains("twin-only-credential"));
    let limited = run(&cache, "max_pages=1", false);
    assert!(limited.status.success(), "{limited:?}");
    let limited: Value = serde_json::from_slice(&limited.stdout).unwrap();
    let limited = &limited["candidate_sets"][0];
    assert_eq!(limited["status"], "incomplete_pagination");
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["candidates"].as_array().unwrap().len(), 1);
    served.join().unwrap();
    let replay = run(&cache, "max_pages=2", true);
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, capture.stdout);

    fs::write(raw_path, b"corrupt response").unwrap();
    let corrupt = run(&cache, "max_pages=2", true);
    assert_eq!(corrupt.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&corrupt.stdout).contains("digest"));
    let missing = run(&dir.path().join("missing"), "max_pages=2", true);
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stdout).contains("No OpenFIGI search receipt"));
    assert!(!dir.path().join("missing").exists());
}

#[test]
#[ignore = "requires the retained public Cohort 171 captures in CANON_OPENFIGI_COHORT171_DIR"]
fn openfigi_search_replays_real_cohort171_edge_cases() {
    let root = std::path::PathBuf::from(
        std::env::var_os("CANON_OPENFIGI_COHORT171_DIR").expect("retained capture directory"),
    );
    let replay = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args(["registry", "search", "--seed"])
        .arg(root.join("seed.jsonl"))
        .args(["--seed-column", "query", "--cache"])
        .arg(root.join("cache"))
        .args([
            "--replay",
            "--provider-config",
            "currency=USD",
            "--provider-config",
            "marketSecDes=Corp",
            "--provider-config",
            "max_pages=3",
        ])
        .env_remove("OPENFIGI_API_KEY")
        .output()
        .unwrap();
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, fs::read(root.join("search.json")).unwrap());
    let replay: Value = serde_json::from_slice(&replay.stdout).unwrap();
    let sets = replay["candidate_sets"].as_array().unwrap();
    assert_eq!(sets.len(), 3);
    let records = |query: &str| {
        let set = sets.iter().find(|set| set["query"] == query).unwrap();
        assert_eq!(set["status"], "complete", "{set}");
        set["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|candidate| &candidate["record"])
            .collect::<Vec<_>>()
    };
    let ccblue = records("CCBlue Bidco");
    let pik = ccblue
        .iter()
        .find(|record| record["figi"] == "BBG01KV77QZ1")
        .unwrap();
    assert_eq!(pik["name"], Value::Null);
    assert_eq!(pik["securityType"], "PIK TERM");
    assert_eq!(pik["ticker"], "CCBBID L 12/21/28 1");

    let datavant = records("CT Technologies Intermediate Holdings");
    let same_maturity = datavant
        .iter()
        .filter(|record| {
            record["ticker"]
                .as_str()
                .is_some_and(|ticker| ticker.contains("09/02/31"))
        })
        .collect::<Vec<_>>();
    assert_eq!(same_maturity.len(), 4);
    assert!(
        same_maturity
            .iter()
            .any(|record| record["securityType"] == "TERM")
    );
    assert!(
        same_maturity
            .iter()
            .any(|record| record["securityType"] == "DELAY-DRAW TERM")
    );

    let ppt = records("PPT Purchaser");
    assert_eq!(ppt.len(), 1);
    assert_eq!(ppt[0]["securityDescription"], "VICPUR Float 12/22/32");
}

#[test]
fn operator_json_provider_catalog_matches_cli() {
    // Drift guard: the static manifest's `providers` must equal the live catalog
    // the CLI emits, so agents reading either surface get identical answers.
    let (_, cli) = run_json(&["registry", "providers", "--emit", "json"]);
    let (_, describe) = run_json(&["--describe"]);
    let manifest: Value = serde_json::from_str(OPERATOR_JSON).unwrap();
    assert_eq!(
        manifest["providers"], cli["providers"],
        "operator.json providers catalog drifted from `canon registry providers`"
    );
    assert_eq!(
        describe["providers"], cli["providers"],
        "canon --describe providers catalog drifted from live provider catalog"
    );
}

#[test]
fn operator_json_declares_provider_discovery_subcommands() {
    let manifest: Value = serde_json::from_str(OPERATOR_JSON).unwrap();
    let names: Vec<&str> = manifest["commands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"registry providers"));
    assert!(names.contains(&"registry provider-schema"));
}

#[test]
fn provider_schema_openfigi_publishes_the_full_contract() {
    let (code, schema) = run_json(&["registry", "provider-schema", "openfigi", "--emit", "json"]);
    assert_eq!(code, 0);
    assert_eq!(schema["version"], "canon_registry_provider_schema.v0");
    assert_eq!(schema["id"], "openfigi");

    // id types + inference
    let id_types: Vec<&str> = schema["id_types"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(id_types, ["ID_CUSIP", "ID_ISIN", "ID_SEDOL"]);
    assert_eq!(schema["id_type_inference"]["cusip"], "ID_CUSIP");

    let options = schema["options"].as_array().unwrap();
    let find = |key: &str| {
        options
            .iter()
            .find(|o| o["key"] == key)
            .unwrap_or_else(|| panic!("option {key} present"))
    };

    // secret flag + env fallback on api_key
    let api_key = find("api_key");
    assert_eq!(api_key["secret"], true);
    assert_eq!(api_key["env_fallback"], "OPENFIGI_API_KEY");

    // interval filter typing
    assert_eq!(find("coupon")["type"], "numeric_interval");
    assert_eq!(find("maturity")["type"], "date_interval");
    assert_eq!(find("includeUnlistedEquities")["type"], "bool");
    assert_eq!(find("exchCode")["type"], "string");

    // mutual exclusion + interval encoding rule are discoverable
    let exclusions = schema["mutual_exclusions"].as_array().unwrap();
    assert!(exclusions.iter().any(|pair| {
        let set: Vec<&str> = pair
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        set.contains(&"exchCode") && set.contains(&"micCode")
    }));
    assert!(schema["interval_encoding"].is_string());
}

#[test]
fn provider_catalog_and_schemas_are_deterministic_and_catalog_backed() {
    let (_, first_catalog) = run_json(&["registry", "providers", "--emit", "json"]);
    let (_, second_catalog) = run_json(&["registry", "providers", "--emit", "json"]);
    assert_eq!(first_catalog, second_catalog);

    let ids = provider_ids(&first_catalog);
    assert_eq!(
        ids,
        ids.iter()
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>(),
        "provider catalog ids must be unique and sorted"
    );

    for id in ids {
        let (_, first_schema) = run_json(&["registry", "provider-schema", id, "--emit", "json"]);
        let (_, second_schema) = run_json(&["registry", "provider-schema", id, "--emit", "json"]);
        assert_eq!(
            first_schema, second_schema,
            "provider schema {id} drifted across identical invocations"
        );
        assert_eq!(first_schema["version"], "canon_registry_provider_schema.v0");
        assert_eq!(first_schema["id"], id);

        let option_keys = first_schema["options"]
            .as_array()
            .unwrap_or_else(|| panic!("{id} options array"))
            .iter()
            .filter_map(|option| option["key"].as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            option_keys.iter().copied().collect::<BTreeSet<_>>().len(),
            option_keys.len(),
            "{id} provider schema option keys must be unique"
        );
    }
}

#[test]
fn provider_schema_unknown_provider_refuses_with_recovery_path() {
    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args(["registry", "provider-schema", "bogus", "--emit", "json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["outcome"], "REFUSAL");
    assert_eq!(value["refusal"]["code"], "E_PARSE");
    // The recovery path points the agent at the discovery command.
    assert_eq!(
        value["refusal"]["next_command"],
        "canon registry providers --emit json"
    );
    let available: Vec<&str> = value["refusal"]["detail"]["available_providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(available.contains(&"openfigi"));
}

#[test]
fn provider_schema_summary_is_human_readable() {
    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args([
            "registry",
            "provider-schema",
            "openfigi",
            "--emit",
            "summary",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("provider-config options:"));
    assert!(text.contains("api_key (string, secret, env OPENFIGI_API_KEY)"));
    assert!(text.contains("mutually exclusive: exchCode | micCode"));
}

fn provider_ids(catalog: &Value) -> Vec<&str> {
    catalog["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .map(|provider| provider["id"].as_str().expect("provider id"))
        .collect()
}
