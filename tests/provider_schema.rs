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
    assert!(ids.contains(&"sec-edgar"));
    assert!(ids.contains(&"gleif"));
}

#[test]
fn sec_schema_declares_offline_interpretation_and_a_pinned_index() {
    let (code, schema) = run_json(&["registry", "provider-schema", "sec-edgar"]);
    assert_eq!(code, 0);
    assert_eq!(schema["operations"], json!(["interpret"]));
    assert_eq!(schema["grain"], "organisation");
    assert_eq!(schema["options"][0]["key"], "snapshot");
    assert_eq!(schema["interval_encoding"], "formerNames [from,to)");
    assert_eq!(schema["seed_columns"], json!(["cik"]));
}

#[test]
fn search_schema_lists_filters_and_capture_options() {
    let (code, schema) = run_json(&["registry", "provider-schema", "openfigi-search"]);
    assert_eq!(code, 0);
    assert_eq!(schema["id"], "openfigi-search");
    assert_eq!(schema["operations"], json!(["capture", "interpret"]));
    assert_eq!(schema["grain"], "instrument");
    assert_eq!(schema["offline"], "replay and interpret");
    assert_eq!(
        run_json(&["registry", "provider-schema", "openfigi"]).1["operations"],
        json!(["build"])
    );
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
    let first = r#"{"data":[{"figi":"BBG01OPEN001","name":"OCP CLO 2024-37","ticker":"OCP 04/12/30","securityType":"CF","securityType2":"LL"}],"next":"opaque-page-two"}"#;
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
            command
                .args(["--source", "openfigi-search", "--replay"])
                .env_remove("OPENFIGI_API_KEY");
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
    assert_eq!(run(&cache, "max_pages=1", true).stdout, limited.stdout);
    let limited: Value = serde_json::from_slice(&limited.stdout).unwrap();
    let limited = &limited["candidate_sets"][0];
    assert_eq!(limited["status"], "incomplete_pagination");
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["candidates"].as_array().unwrap().len(), 1);
    served.join().unwrap();
    let replay = run(&cache, "max_pages=2", true);
    assert!(replay.status.success(), "{replay:?}");
    assert_eq!(replay.stdout, capture.stdout);

    let filing = dir.path().join("filing.jsonl");
    fs::write(&filing, r#"{"obs_id":"clo","entity_type":"instrument","surface":"OCP CLO 2024-37","attrs":{"currency":"USD","subtype":"CF","maturity":"2030-04-12"}}"#).unwrap();
    let profile = dir.path().join("profile.yml");
    fs::write(&profile, "version: canon.openfigi.match_profile.v1\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args(["registry", "search-evidence", "--observations"])
        .arg(&filing)
        .arg("--profile")
        .arg(&profile)
        .arg("--cache")
        .arg(&cache)
        .args([
            "--provider-config",
            &endpoint,
            "--provider-config",
            "marketSecDes=Mtge",
            "--provider-config",
            "currency=USD",
            "--provider-config",
            "max_pages=1",
        ])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let truncated_set = &report["matches"][0];
    assert_eq!(truncated_set["status"], "incomplete_pagination");
    assert_eq!(truncated_set["candidates"][0]["verdict"], "exact");
    assert_eq!(report["observations"], json!([]));
    assert_eq!(report["evidence"], json!([]));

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
fn concurrent_openfigi_capture_resumes_one_chain_and_keeps_revision_pins() {
    let temp = tempfile::tempdir().unwrap();
    let seed = temp.path().join("seed.csv");
    fs::write(&seed, "name\nCohort\n").unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
    let first = r#"{"data":[{"figi":"ABC"}],"next":"second"}"#;
    let second = r#"{"data":[{"figi":"DEF"}]}"#;
    let cap = first.len() + second.len();
    let command = |revision: &str, scope: &str, limit: usize, offline: bool| {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_canon"));
        cmd.env_clear()
            .env("HOME", temp.path())
            .args(["registry", "search", "--seed"])
            .arg(&seed)
            .args(["--seed-column", "name", "--cache"])
            .arg(temp.path().join("cache"))
            .args([
                "--rate-limit-ms",
                "1",
                "--provider-config",
                &endpoint,
                "--provider-config",
                "max_pages=2",
                "--provider-config",
                &format!("max_bytes={limit}"),
                "--provider-config",
                "max_calls=3",
                "--provider-config",
                "deadline_ms=15000",
                "--provider-config",
                &format!("revision={revision}"),
                "--provider-config",
                &format!("scope={scope}"),
                "--provider-config",
                "as_of=2026-01-01",
            ]);
        if offline {
            cmd.arg("--replay");
        } else {
            cmd.env("OPENFIGI_API_KEY", "secret-in-process-only");
        }
        cmd
    };
    let serve = |body: &str, start: Option<&str>, etag: &str| {
        let mut request = server
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap();
        let mut data = String::new();
        request.as_reader().read_to_string(&mut data).unwrap();
        let raw: Value = serde_json::from_str(&data).unwrap();
        assert_eq!(raw["start"].as_str(), start);
        let response = tiny_http::Response::new(
            tiny_http::StatusCode(200),
            vec![tiny_http::Header::from_bytes("ETag", etag).unwrap()],
            std::io::Cursor::new(body.as_bytes().to_vec()),
            None,
            None,
        );
        request.respond(response).unwrap();
    };
    let launch = |revision: &str, limit: usize| {
        command(revision, "alpha", limit, false)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let interrupted = launch("r1", cap);
    serve(first, None, "stable");
    let pending = server
        .recv_timeout(Duration::from_secs(15))
        .unwrap()
        .unwrap();
    let mut interrupted = interrupted;
    interrupted.kill().unwrap();
    interrupted.wait().unwrap();
    drop(pending);
    let left = launch("r1", cap);
    let right = launch("r1", cap);
    serve(second, Some("second"), "stable");
    let a = left.wait_with_output().unwrap();
    let b = right.wait_with_output().unwrap();
    assert!(a.status.success() && b.status.success(), "{a:?} {b:?}");
    assert_eq!(a.stdout, b.stdout);
    let output: Value = serde_json::from_slice(&a.stdout).unwrap();
    assert_eq!(
        output["candidate_sets"][0]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(output["candidate_sets"][0]["status"], "complete");
    let cached = command("r1", "alpha", cap, true).output().unwrap();
    assert_eq!(cached.stdout, a.stdout);
    assert!(
        !command("r1", "beta", cap, true)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !command("r2", "alpha", cap, true)
            .output()
            .unwrap()
            .status
            .success()
    );
    let changed = launch("r2", cap);
    serve(first, None, "original");
    serve(second, Some("second"), "different");
    assert!(!changed.wait_with_output().unwrap().status.success());
    let overflow = launch("r3", cap - 1);
    serve(first, None, "stable");
    serve(second, Some("second"), "stable");
    assert!(!overflow.wait_with_output().unwrap().status.success());
    let repeated = launch("r4", cap * 2);
    serve(first, None, "same");
    serve(first, Some("second"), "same");
    assert!(!repeated.wait_with_output().unwrap().status.success());
    assert_eq!(
        command("r1", "alpha", cap, true).output().unwrap().stdout,
        a.stdout
    );
    assert!(server.try_recv().unwrap().is_none());
    for entry in fs::read_dir(temp.path().join("cache/provider-capture")).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("secret-in-process-only"));
    }
    let foreign = launch("r5", cap * 4);
    serve(
        r#"{"data":[{"figi":"XYZ"}],"next":"https://other.invalid/page"}"#,
        None,
        "stable",
    );
    assert!(!foreign.wait_with_output().unwrap().status.success());
    assert!(server.try_recv().unwrap().is_none());
    let receipt_path = fs::read_dir(temp.path().join("cache/openfigi-search"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let receipt: Value = serde_json::from_slice(&fs::read(receipt_path).unwrap()).unwrap();
    assert_eq!(receipt["totals"], json!([3, cap]));
    assert_eq!(receipt["pages"][0]["response_bytes"], first.len());
    assert_eq!(receipt["pages"][1]["response_bytes"], second.len());
    println!("capture calls=10 resumed_pages=1 bytes={cap} successful_receipts=1");
}

#[test]
#[ignore = "requires the pinned Twinning REST binary"]
fn twinning_openfigi_capture_replays_without_reissuing_a_complete_chain() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("seed.csv"), "name\nTwin Issuer\nTwin Issuer\n").unwrap();
    let stub = |id: &str, body: Value, reply: Value| {
        json!({
            "id":id,"method":"POST","path":"/v3/search","status":200,
            "when":{"body-json-equals":body},"body":reply
        })
    };
    let first = stub(
        "page-one",
        json!({"query":"Twin Issuer"}),
        json!({"data":[{"figi":"ABC"}],"next":"second"}),
    );
    let second = stub(
        "page-two",
        json!({"query":"Twin Issuer","start":"second"}),
        json!({"data":[{"figi":"DEF"}]}),
    );
    let spec = json!({"openapi":"3.0.3","info":{"title":"OpenFIGI","version":"1"},
        "paths":{"/v3/search":{"post":{"responses":{"200":{"description":"page"}}}}},
        "x-twinning":{"response-stubs":[first,second]}});
    fs::write(root.join("spec.json"), serde_json::to_vec(&spec).unwrap()).unwrap();
    let binary = std::env::var_os("TWINNING_BIN").expect("provide the pinned Twinning executable");
    let child = format!(
        r#""{}" registry search --seed seed.csv --seed-column name --cache cache --rate-limit-ms 1 --provider-config base_url="$TWIN_BASE_URL/v3/search" --provider-config revision=wire --provider-config max_pages=2 --provider-config max_calls=3 --provider-config max_bytes=128 > result.json"#,
        env!("CARGO_BIN_EXE_canon")
    );
    let run = std::process::Command::new(binary)
        .current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .args([
            "rest",
            "--json",
            "--host",
            "127.0.0.1",
            "--port",
            "0",
            "--spec",
            "spec.json",
            "--report",
            "twin.json",
            "--run",
            &child,
        ])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let report: Value = serde_json::from_slice(&fs::read(root.join("twin.json")).unwrap()).unwrap();
    assert_eq!(
        report["session"]["response_stubs"],
        json!({"page-one":1,"page-two":1})
    );
    let original: Value =
        serde_json::from_slice(&fs::read(root.join("result.json")).unwrap()).unwrap();
    assert_eq!(original["candidate_sets"][0]["status"], "complete");
    assert_eq!(
        original["candidate_sets"][0]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let receipt: Value = serde_json::from_slice(
        &fs::read(
            fs::read_dir(root.join("cache/openfigi-search"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path(),
        )
        .unwrap(),
    )
    .unwrap();
    let endpoint = format!(
        "base_url={}",
        receipt["request"]["endpoint"].as_str().unwrap()
    );
    assert!(endpoint.starts_with("base_url=http://127.0.0.1:"));
    for offline in [false, true] {
        let mut replay = Command::new(env!("CARGO_BIN_EXE_canon"));
        replay
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .args([
                "registry",
                "search",
                "--seed",
                "seed.csv",
                "--seed-column",
                "name",
                "--cache",
                "cache",
                "--provider-config",
                &endpoint,
                "--provider-config",
                "revision=wire",
                "--provider-config",
                "max_pages=2",
                "--provider-config",
                "max_calls=3",
                "--provider-config",
                "max_bytes=128",
            ]);
        if offline {
            replay.arg("--replay");
        }
        let result = replay.assert().success();
        assert_eq!(
            result.get_output().stdout,
            fs::read(root.join("result.json")).unwrap()
        );
    }
    println!("Twinning REST calls=2 warm=0 replay=0");
}

#[test]
fn openfigi_search_evidence_replays_fail_closed_and_enters_a_session() {
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let candidate = |figi: &str, name: Option<&str>, date: &str, kind: &str, description: &str| {
        json!({
            "figi": figi, "name": name, "securityType": kind, "marketSector": "Mtge",
            "ticker": format!("TWIN {date}"), "securityDescription": description,
        })
    };
    let mut exact = candidate(
        "BBG000000001",
        Some("OCP CLO 2024-37"),
        "04/12/30",
        "CLASS A",
        "CLASS A USD",
    );
    exact["compositeFIGI"] = json!("BBG000000101");
    let month = candidate(
        "BBG000000002",
        Some("March Holdings"),
        "03/11/2031",
        "TERM",
        "TERM USD",
    );
    let header = json!({"figi":"BBG000000003","name":"March Holdings","ticker":"MRCH 03/11/31"});
    let wrong_currency = candidate(
        "BBG000000004",
        Some("Cash Buyer"),
        "04/12/30",
        "TERM",
        "TERM EUR",
    );
    let wrong_subtype = candidate(
        "BBG000000005",
        Some("Draw Buyer"),
        "04/12/30",
        "REV",
        "REV USD",
    );
    let mut ambiguous = [
        candidate(
            "BBG000000006",
            Some("Split Buyer"),
            "04/12/30",
            "TERM",
            "TERM USD",
        ),
        candidate(
            "BBG000000007",
            Some("Split Buyer"),
            "04/12/30",
            "TERM",
            "TERM USD",
        ),
    ];
    for record in &mut ambiguous {
        record["compositeFIGI"] = json!("BBG000000106");
    }
    let full_name = "Long Exact Borrower Name HoldCo";
    let clipped = full_name.chars().take(24).collect::<String>();
    let review_tier = candidate(
        "BBG000000008",
        Some(&clipped),
        "04/12/30",
        "TERM",
        "TERM USD",
    );
    let full_tier = "Long Exact HoldCo Buyer Limited";
    let safe_clip = full_tier.chars().take(24).collect::<String>();
    let matched_tier = candidate(
        "BBG000000009",
        Some(&safe_clip),
        "04/12/30",
        "TERM",
        "TERM USD",
    );
    let wrong_tier = candidate(
        "BBG000000013",
        Some("Long Exact OpCo Buyer Li"),
        "04/12/30",
        "TERM",
        "TERM USD",
    );
    let weak = candidate(
        "BBG000000010",
        Some("Near Buyer"),
        "04/15/30",
        "TERM",
        "TERM USD",
    );
    let mut null_name = candidate(
        "BBG000000011",
        None,
        "04/12/30",
        "PIK TERM",
        "Float 04/12/30",
    );
    null_name["ticker"] = json!("TWINPIK L 04/12/30");
    let boundary = candidate(
        "BBG000000012",
        Some("Boundary Buyer"),
        "09/02/31",
        "TERM",
        "TERM USD",
    );
    let mut renamed = candidate(
        "BBG000000014",
        Some("New Name LLC"),
        "04/12/30",
        "TERM",
        "TERM USD",
    );
    renamed["ticker"] = json!("OLDCO L 04/12/30");
    let cases = [
        (
            "exact",
            "OCP CLO 2024-37",
            "2030-04-12",
            "CLASS A",
            vec![exact],
            "matched",
        ),
        (
            "month",
            "March Holding",
            "2031-03",
            "TERM",
            vec![month, header],
            "matched",
        ),
        (
            "header_only",
            "Lone Header",
            "2031-03",
            "TERM",
            vec![json!({
                "figi":"BBG000000015","name":"Lone Header","ticker":"LONE 03/11/31",
                "securityDescription":"TERM USD"
            })],
            "no_match",
        ),
        (
            "cash",
            "Cash Buyer",
            "2030-04-12",
            "TERM",
            vec![wrong_currency],
            "no_match",
        ),
        (
            "draw",
            "Draw Buyer",
            "2030-04-12",
            "DDTL",
            vec![wrong_subtype],
            "no_match",
        ),
        (
            "split",
            "Split Buyer",
            "2030-04-12",
            "TERM",
            Vec::from(ambiguous),
            "ambiguous",
        ),
        (
            "tier_hidden",
            full_name,
            "2030-04-12",
            "TERM",
            vec![review_tier],
            "review",
        ),
        (
            "tier_present",
            full_tier,
            "2030-04-12",
            "TERM",
            vec![matched_tier],
            "matched",
        ),
        (
            "tier_wrong",
            "Long Exact HoldCo Buyer Corporation",
            "2030-04-12",
            "TERM",
            vec![wrong_tier],
            "no_match",
        ),
        (
            "weak",
            "Near Buyer",
            "2030-04-12",
            "TERM",
            vec![weak],
            "review",
        ),
        (
            "ticker",
            "Ticker BidCo",
            "2030-04-12",
            "PIK TERM",
            vec![null_name],
            "matched",
        ),
        (
            "boundary",
            "Boundary Buyer",
            "2031-08",
            "TERM",
            vec![boundary],
            "review",
        ),
        (
            "renamed",
            "Old Name Holdings",
            "2030-04-12",
            "TERM",
            vec![renamed],
            "matched",
        ),
    ];
    let mut expected = BTreeMap::new();
    let mut provider_pages = BTreeMap::new();
    let mut filings = Vec::new();
    let mut seeds = Vec::new();
    let weak_id = "weak\u{a0}";
    for (id, issuer, maturity, subtype, candidates, status) in cases {
        let id = if id == "weak" { weak_id } else { id };
        let mut filing = json!({
            "obs_id": id, "entity_type": "instrument", "surface": format!("{issuer}: {subtype}"),
            "source": {"channel":"filing","id":"fixture","lineage":"filing:fixture"},
            "attrs": {"issuer":issuer,"currency":"USD","subtype":subtype,"maturity":maturity},
        });
        if id == "exact" {
            filing["keys"] = json!({"figi": "BBG000000001"});
        }
        filings.push(filing);
        seeds.push(json!({"query": issuer}));
        provider_pages.insert(issuer.to_string(), json!({"data": candidates}));
        expected.insert(id, status);
    }
    let count = provider_pages.len();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
    let served = thread::spawn(move || {
        for _ in 0..count {
            let mut request = server
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            assert_eq!(request.url(), "/v3/search");
            let mut buffer = String::new();
            request.as_reader().read_to_string(&mut buffer).unwrap();
            let body: Value = serde_json::from_str(&buffer).unwrap();
            assert_eq!(body["marketSecDes"], "Mtge");
            assert_eq!(body["currency"], "USD");
            let page = &provider_pages[body["query"].as_str().unwrap()];
            request
                .respond(tiny_http::Response::from_string(page.to_string()))
                .unwrap();
        }
    });
    let jsonl = |rows: &[Value]| {
        rows.iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>()
    };
    fs::write(root.join("seeds.jsonl"), jsonl(&seeds)).unwrap();
    fs::write(root.join("filings.jsonl"), jsonl(&filings)).unwrap();
    fs::write(root.join("profile.yml"),
        "version: canon.openfigi.match_profile.v1\nmonth_boundary_days: 3\nissuer_aliases:\n  Old Name Holdings: [New Name LLC]\nticker_prefixes:\n  Ticker BidCo: [TWINPIK]\n  Old Name Holdings: [OLDCO]\n").unwrap();
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_canon"));
        cmd.current_dir(root).env_remove("OPENFIGI_API_KEY");
        cmd
    };
    let options = [
        "--provider-config",
        &endpoint,
        "--provider-config",
        "currency=USD",
        "--provider-config",
        "marketSecDes=Mtge",
    ];
    command()
        .args([
            "registry",
            "search",
            "--seed",
            "seeds.jsonl",
            "--seed-column",
            "query",
            "--rate-limit-ms",
            "1",
            "--cache",
            "cache",
        ])
        .args(options)
        .assert()
        .success();
    served.join().unwrap();
    let replay = |emit: &str, source: &[&str]| {
        command()
            .args([
                "registry",
                "search-evidence",
                "--observations",
                "filings.jsonl",
                "--profile",
                "profile.yml",
                "--cache",
                "cache",
                "--emit",
                emit,
            ])
            .args(source)
            .args(options)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone()
    };
    let report = replay("json", &[]);
    for emit in ["json", "observations", "evidence"] {
        assert_eq!(
            replay(emit, &[]),
            replay(emit, &["--source", "openfigi-search"])
        );
    }
    let report: Value = serde_json::from_slice(&report).unwrap();
    assert_eq!(report["version"], "canon.openfigi.search_evidence.v1");
    let matches = report["matches"].as_array().unwrap();
    assert_eq!(matches.len(), expected.len());
    for matched in matches {
        let id = matched["obs_id"].as_str().unwrap();
        assert_eq!(matched["status"], expected[id], "{matched}");
    }
    let evidence = report["evidence"].as_array().unwrap();
    assert_eq!(evidence.len(), 7);
    let for_filing = |id: &str| evidence.iter().find(|row| row["left"] == id).unwrap();
    for (id, precision) in [
        ("exact", "exact_day"),
        ("month", "exact_month_year"),
        (weak_id, "day_within_4d"),
        ("boundary", "month_boundary"),
    ] {
        assert_eq!(for_filing(id)["basis"]["match_precision"], precision);
        assert_eq!(for_filing(id)["source"]["channel"], "openfigi_v3_search");
        let sha256 = for_filing(id)["basis"]["response_sha256"].as_str().unwrap();
        let bytes = fs::read(root.join("cache/oci/blobs/sha256").join(&sha256[7..])).unwrap();
        assert_eq!(
            for_filing(id)["source"]["content_hash"],
            canon::witness::hash_bytes(&bytes)
        );
    }
    let observations = report["observations"].as_array().unwrap();
    let provider_for = |id: &str| {
        observations
            .iter()
            .find(|row| row["obs_id"] == for_filing(id)["right"])
            .unwrap()
    };
    assert_eq!(provider_for("exact")["keys"]["figi"], "BBG000000001");
    assert_eq!(for_filing("exact")["type"], "same_key");
    assert_eq!(
        provider_for("exact")["keys"]["composite_figi"],
        "BBG000000101"
    );
    assert_eq!(provider_for(weak_id)["keys"], json!({}));
    assert_eq!(provider_for("boundary")["keys"], json!({}));
    assert_eq!(provider_for("ticker")["keys"]["figi"], "BBG000000011");
    assert_eq!(
        fs::read_to_string(root.join("filings.jsonl")).unwrap(),
        jsonl(&filings)
    );

    fs::write(root.join("providers.jsonl"), replay("observations", &[])).unwrap();
    fs::write(root.join("evidence.jsonl"), replay("evidence", &[])).unwrap();
    fs::write(root.join("registries.yml"), "version: canon.session.registries.v1\nkinds:\n  instrument:\n    registry: registry\n    registry_id: instruments\n    canonical_type: instrument\n    prefix: INS\n    zero_pad: 4\n    alias_file: aliases.json\n").unwrap();
    command()
        .args([
            "session",
            "init",
            "--goal",
            "OpenFIGI replay",
            "--work-dir",
            "work",
            "--registries",
            "registries.yml",
        ])
        .assert()
        .success();
    for (verb, file, count) in [
        ("ingest", "filings.jsonl", 13),
        ("ingest", "providers.jsonl", 7),
        ("assert", "evidence.jsonl", 7),
    ] {
        let output = command()
            .args(["session", verb, "work", file])
            .assert()
            .success();
        let receipt: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
        assert_eq!(receipt["accepted"], count, "{receipt}");
        assert_eq!(receipt["rejected"], json!([]), "{receipt}");
    }
    fs::write(root.join("rules.yaml"), "version: canon.entity.session.rules.v1\nkeys:\n  authoritative: [figi]\ntier_a:\n  evidence_types: [same_key]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 1\n  min_distinct_lineages: 1\n").unwrap();
    let solved = command()
        .args(["session", "solve", "work", "--rules", "rules.yaml"])
        .assert()
        .success();
    let solved: Value = serde_json::from_slice(&solved.get_output().stdout).unwrap();
    assert_eq!(solved["summary"]["node_count"], 20);
    assert_eq!(solved["summary"]["accepted_tier_a"], 1);
    assert_eq!(solved["summary"]["accepted_tier_b"], 4);
    assert_eq!(for_filing(weak_id)["type"], "context_candidate");
    command()
        .args(["session", "commit", "work", "--bump", "patch"])
        .assert()
        .success();
    let exported = command()
        .args([
            "session",
            "export",
            "work",
            "--format",
            "evidence-closure",
            "--out",
            "closures",
        ])
        .assert()
        .success();
    let exported: Value = serde_json::from_slice(&exported.get_output().stdout).unwrap();
    let receipt = for_filing("exact")["basis"]["response_sha256"]
        .as_str()
        .unwrap();
    assert!(
        exported["closures"]
            .as_array()
            .unwrap()
            .iter()
            .any(|closure| {
                let directory = root
                    .join("closures")
                    .join(closure["directory"].as_str().unwrap());
                let observations =
                    fs::read_to_string(directory.join("observations.jsonl")).unwrap();
                observations.contains(receipt)
                    && observations.contains("\"obs_id\":\"exact\"")
                    && observations.contains(provider_for("exact")["obs_id"].as_str().unwrap())
            }),
        "{exported}"
    );
}

#[test]
fn search_evidence_checks_issuer_tiers_seniority_and_currency_in_verified_pages() {
    // One synthetic provider page, replayed offline under two profiles.
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let names = [
        ("Nasuni Corporation", "NASUNI CORP", "matched"),
        ("Northern Limited", "NORTHERN LTD", "matched"),
        ("Delta Incorporated", "DELTA INC", "matched"),
        ("River B.V.", "RIVER BV", "matched"),
        (
            "Sonny's Enterprises, LLC",
            "SONNYS ENTERPRISES LLC",
            "matched",
        ),
        (
            "Premier Care Dental Management LLC",
            "PREMIER CARE DENTAL",
            "no_match",
        ),
        (
            "Cornerstone Building Brands, Inc.",
            "CORNERSTONE BUILDING",
            "no_match",
        ),
        (
            "Patriot Acquireco L.L.C.",
            "PATRIOT ACQUIRECO LLC",
            "matched",
        ),
        ("Isotope FinCo S.a r.l.", "ISOTOPE FINCO SARL", "matched"),
        (
            "L.A. Specialty Produce Co., LLC",
            "LA SPECIALTY PRODUCE CO",
            "matched",
        ),
        ("Businessolver.com, Inc.", "BUSINESSOLVERCOM INC", "matched"),
        (
            "Choice Health at Home, LLC",
            "CHOICE HEALTH AT HOME LL",
            "matched",
        ),
        (
            "Greenlight Intermediate II, Inc.",
            "GREENLIGHT INTERMEDIATE",
            "matched",
        ),
        (
            "Hunter Communications & Technologies LLC",
            "HUNTER COMMUNICATIONS &",
            "matched",
        ),
        (
            "Project Ruby Ultimate Parent Corp.",
            "PROJECT RUBY ULTIMATE PARE",
            "review",
        ),
        (
            "Process Insights Acquisition, Inc.",
            "PROCESS INSIGHTS ACQUI",
            "review",
        ),
        (
            "Some Long Name Trading HoldCo",
            "SOME LONG NAME TRADING",
            "review",
        ),
        ("Alpha HoldCo", "ALPHA OPCO", "no_match"),
        ("Short Issuer Services", "SHORT ISSUER", "no_match"),
        ("River Company", "RIVER INC", "no_match"),
    ];
    let record = |index: usize, name: &str, kind: &str, description: &str| {
        json!({
            "figi":format!("BBG{index:09}"),"name":name,"securityType":kind,"marketSector":"Corp",
            "ticker":"TEST 12/22/32","securityDescription":description
        })
    };
    let mut records: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, (_, name, _))| record(i, name, "TERM", "TL USD"))
        .collect();
    records.extend([
        record(50,"Dual Borrower","TERM","TL 1L USD"),
        record(51,"Dual Borrower","TERM","TL 2L USD"),
        record(52,"Unknown Rank","TERM","TL 11L USD"),
        record(53,"Mixed Rank","TERM","TL 1L 2L USD"),
        record(54,"PPT Purchaser","PRIV PLACEMENT","VICPUR Float 12/22/32"),
        record(55,"Other Placement","PRIV PLACEMENT","VICPUR EUR 12/22/32"),
        record(56,"Domestic Note","DOMESTIC","Float 12/22/32"),
        json!({"figi":"BBG000000057","name":"Dual Borrower","securityDescription":"TL 1L USD","ticker":"TEST 12/22/32"}),
    ]);
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
    let served = thread::spawn(move || {
        let req = server
            .recv_timeout(Duration::from_secs(15))
            .unwrap()
            .unwrap();
        req.respond(tiny_http::Response::from_string(
            json!({"data":records}).to_string(),
        ))
        .unwrap();
    });
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_canon"));
        cmd.current_dir(root).env_remove("OPENFIGI_API_KEY");
        cmd
    };
    let options = [
        "--cache",
        "cache",
        "--provider-config",
        &endpoint,
        "--provider-config",
        "marketSecDes=Corp",
    ];
    fs::write(root.join("seed.jsonl"), "{\"query\":\"comparison\"}\n").unwrap();
    command()
        .args([
            "registry",
            "search",
            "--seed",
            "seed.jsonl",
            "--seed-column",
            "query",
        ])
        .args(options)
        .assert()
        .success();
    served.join().unwrap();
    let mut filings = String::new();
    let mut add = |id: &str, issuer: &str, kind: &str, rank: Option<&str>| {
        let row = json!({"obs_id":id, "entity_type":"instrument", "surface":issuer,
            "attrs":{"openfigi_query":"comparison","currency":"USD","subtype":kind,"maturity":"2032-12-22","seniority":rank}});
        filings.push_str(&format!("{row}\n"));
    };
    for (issuer, _, _) in names {
        add(issuer, issuer, "TERM", None);
    }
    add(
        "legacy_tier",
        "Cornerstone Building Midco, Inc.",
        "TERM",
        None,
    );
    add("first", "Dual Borrower", "TERM", Some("1L"));
    add("second", "Dual Borrower", "TERM", Some("2L"));
    add("undeclared", "Dual Borrower", "TERM", Some("other"));
    add("unspecified", "Dual Borrower", "TERM", None);
    add("unknown", "Unknown Rank", "TERM", Some("1L"));
    add("mixed", "Mixed Rank", "TERM", Some("1L"));
    add("placement", "PPT Purchaser", "PRIV PLACEMENT", None);
    add("conflict", "Other Placement", "PRIV PLACEMENT", None);
    add("domestic", "Domestic Note", "DOMESTIC", None);
    fs::write(root.join("rows.jsonl"), filings).unwrap();
    let replay_command = |settings: &str| {
        fs::write(
            root.join("profile.yaml"),
            format!("version: canon.openfigi.match_profile.v1\n{settings}"),
        )
        .unwrap();
        let mut cmd = command();
        cmd.args([
            "registry",
            "search-evidence",
            "--observations",
            "rows.jsonl",
            "--profile",
            "profile.yaml",
        ])
        .args(options);
        cmd
    };
    for settings in [
        "seniority_tokens: [1L, 1l]",
        "seniority_tokens: ['1 L']",
        "currency_by_security_type: {TERM: ZZZ}",
        "currency_by_security_type: {TERM: USD, term: CAD}",
        "word_boundary_truncation_limit: 11",
    ] {
        replay_command(settings).assert().failure();
    }
    let replay = |settings: &str| -> Value {
        let output = replay_command(settings).assert().success();
        serde_json::from_slice(&output.get_output().stdout).unwrap()
    };
    let report = replay(
        "seniority_tokens: [1L, 2L, SUB, UNSEC]\ncurrency_by_security_type: {PRIV PLACEMENT: USD}\n",
    );
    let row = |id: &str| {
        report["matches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["obs_id"] == id)
            .unwrap()
    };
    for (issuer, _, status) in names {
        assert_eq!(row(issuer)["status"], status, "{issuer}");
    }
    for (id, status) in [
        ("first", "matched"),
        ("second", "matched"),
        ("undeclared", "ambiguous"),
        ("unspecified", "ambiguous"),
        ("unknown", "review"),
        ("mixed", "review"),
        ("placement", "review"),
        ("conflict", "no_match"),
        ("domestic", "review"),
    ] {
        assert_eq!(row(id)["status"], status, "{id}");
    }
    let evidence = |id: &str| {
        report["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["left"] == id)
            .unwrap()
    };
    assert_eq!(evidence("first")["basis"]["figi"], "BBG000000050");
    assert_eq!(evidence("second")["basis"]["figi"], "BBG000000051");
    assert_eq!(evidence("first")["basis"]["seniority"], "1L");
    assert!(
        row("first")["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["reason"] == "deal_header")
    );
    let hint = evidence("placement");
    assert_eq!(hint["type"], "context_candidate");
    assert_eq!(hint["basis"]["currency_by_security_type"], "USD");
    let provider = report["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["obs_id"] == hint["right"])
        .unwrap();
    assert_eq!(provider["keys"], json!({}));
    let plain = replay("");
    assert!(
        !plain["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["left"] == "placement")
    );
    let legacy = replay("word_boundary_truncation_limit: 20");
    for (issuer, expected) in [
        ("Premier Care Dental Management LLC", "matched"),
        ("Cornerstone Building Brands, Inc.", "matched"),
        ("legacy_tier", "no_match"),
    ] {
        let matched = legacy["matches"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["obs_id"] == issuer)
            .unwrap();
        assert_eq!(matched["status"], expected, "{issuer}");
    }
}

#[test]
fn openfigi_profiles_can_resolve_reported_misses_without_promoting_conflicts() {
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let row = |figi: &str, name: Option<&str>, ticker: &str, kind: Option<&str>| {
        json!({"figi":figi, "name":name, "ticker":ticker, "securityType":kind,
            "marketSector":"Corp", "securityDescription":"TL 1L USD"})
    };
    let petvet = |figi, ticker| row(figi, Some("PETVET CARE CENTERS LLC"), ticker, Some("TERM"));
    let mut conflicting_subtype = petvet("BBG000000044", "PEVETM L 11/15/29 2");
    conflicting_subtype["securityType2"] = json!("REV");
    let zoom = row(
        "BBG01YGLKWH9",
        Some("USERZOOM TECHNOLOGIES IN"),
        "USETEC L 04/05/29 1",
        Some("TERM"),
    );
    let zoom_stub = row("BBG01KC48174", None, "USETEC L 04/05/29 1", Some("TERM"));
    let mut zoom_conflict = row("BBG000000043", None, "USETEC L 04/05/29 1", Some("TERM"));
    zoom_conflict["securityDescription"] = json!("TL USD");
    let maven = row(
        "BBG01ZWHKKF5",
        Some("MAVENLINK INC"),
        "MAVENL L 06/01/29 2",
        Some("TERM"),
    );
    let maven_rev = row("BBG01KV7FC10", None, "MAVENL L 06/01/29 1", Some("REV"));
    let cases = [
        (
            "perp",
            "PetVet Care Centers, LLC",
            "2029-11",
            "TERM",
            vec![
                petvet("BBG01R1VNDW0", "PEVETM L 11/30/29 1"),
                petvet("BBG00GXJHCQ3", "PEVETM L PERP 1"),
            ],
            "matched",
            "matched",
            Some("BBG01R1VNDW0"),
        ),
        (
            "legal",
            "PetVet Care Centers, LLC",
            "2029-11-15",
            "REV",
            vec![row(
                "BBG023CYGS77",
                Some("PETVET CARE CENTERS"),
                "PEVETM L 11/15/29 1",
                Some("REV"),
            )],
            "matched",
            "matched",
            Some("BBG023CYGS77"),
        ),
        (
            "toggle",
            "GS AcquisitionCo, Inc.",
            "2028-05-25",
            "TERM",
            vec![row(
                "BBG01R79MNF1",
                Some("GS ACQUISITIONCO INC"),
                "GSACQU L 05/25/28 1",
                Some("PIK TERM"),
            )],
            "no_match",
            "matched",
            Some("BBG01R79MNF1"),
        ),
        (
            "stub",
            "UserZoom Technologies, Inc.",
            "2029-04-05",
            "TERM",
            vec![zoom.clone(), zoom_stub],
            "ambiguous",
            "ambiguous",
            None,
        ),
        (
            "bad_stub",
            "UserZoom Technologies, Inc.",
            "2029-04-05",
            "TERM",
            vec![zoom, zoom_conflict],
            "ambiguous",
            "ambiguous",
            None,
        ),
        (
            "clip",
            "Azurite Intermediate Holdings, Inc.",
            "2031-03-19",
            "DDTL",
            vec![row(
                "BBG01RP41P97",
                Some("AZURITE INTERMEDIATE HOL"),
                "AZUINT L 03/19/31 1",
                Some("DELAY-DRAW TERM"),
            )],
            "review",
            "matched",
            Some("BBG01RP41P97"),
        ),
        (
            "sibling",
            "Mavenlink, Inc.",
            "2029-06-01",
            "REV",
            vec![maven.clone(), maven_rev.clone()],
            "review",
            "matched",
            Some("BBG01KV7FC10"),
        ),
        (
            "ticker_conflict",
            "Mavenlink, Inc.",
            "2029-06-01",
            "REV",
            vec![
                maven,
                maven_rev,
                row(
                    "BBG000000041",
                    Some("MAVENLINK HOLDCO"),
                    "MAVENL L 06/01/29 2",
                    Some("TERM"),
                ),
            ],
            "review",
            "review",
            None,
        ),
        (
            "rounded",
            "PetVet Care Centers, LLC",
            "2029-11-15",
            "TERM",
            vec![petvet("BBG01R1VNDW0", "PEVETM L 11/30/29 1")],
            "review",
            "matched",
            Some("BBG01R1VNDW0"),
        ),
        (
            "subtype_conflict",
            "PetVet Care Centers, LLC",
            "2029-11-15",
            "TERM",
            vec![conflicting_subtype],
            "matched",
            "review",
            None,
        ),
        (
            "missing_maturity",
            "PetVet Care Centers, LLC",
            "2029-11-15",
            "TERM",
            vec![
                petvet("BBG01R1VNDW0", "PEVETM L 11/15/29 1"),
                petvet("BBG000000045", "PEVETM L UNKNOWN 2"),
            ],
            "ambiguous",
            "matched",
            Some("BBG01R1VNDW0"),
        ),
        (
            "tranches",
            "PetVet Care Centers, LLC",
            "2029-11-15",
            "TERM",
            vec![
                petvet("BBG01R1VNDW0", "PEVETM L 11/30/29 1"),
                petvet("BBG000000042", "PEVETM L 11/15/29 2"),
            ],
            "ambiguous",
            "ambiguous",
            None,
        ),
        (
            "cross_month",
            "PetVet Care Centers, LLC",
            "2029-12-01",
            "TERM",
            vec![petvet("BBG01R1VNDW0", "PEVETM L 11/30/29 1")],
            "review",
            "review",
            None,
        ),
    ];
    let mut captures = BTreeMap::new();
    let mut next_pages = BTreeMap::new();
    let mut seeds = String::new();
    let mut filings = String::new();
    for (id, issuer, date, subtype, records, ..) in &cases {
        if matches!(*id, "sibling" | "ticker_conflict") {
            captures.insert(*id, json!({"data":&records[..1], "next":id}));
            next_pages.insert(*id, json!({"data":&records[1..]}));
        } else {
            captures.insert(*id, json!({"data":records}));
        }
        seeds.push_str(&format!("{}\n", json!({"query":id})));
        filings.push_str(&format!(
            "{}\n",
            json!({
                "obs_id":id, "entity_type":"instrument", "surface":issuer,
                "attrs":{"openfigi_query":id, "currency":"USD", "subtype":subtype,
                    "maturity":date, "seniority":"1L"}
            })
        ));
    }
    fs::write(root.join("seed.jsonl"), seeds).unwrap();
    fs::write(root.join("filings.jsonl"), filings).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
    let served = thread::spawn(move || {
        for _ in 0..captures.len() + next_pages.len() {
            let mut request = server
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap();
            let mut body = String::new();
            request.as_reader().read_to_string(&mut body).unwrap();
            let query: Value = serde_json::from_str(&body).unwrap();
            let page = match query["start"].as_str() {
                Some(cursor) => &next_pages[cursor],
                None => &captures[query["query"].as_str().unwrap()],
            };
            request
                .respond(tiny_http::Response::from_string(page.to_string()))
                .unwrap();
        }
    });
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_canon"));
        cmd.current_dir(root).env_remove("OPENFIGI_API_KEY");
        cmd
    };
    let options = [
        "--cache",
        "cache",
        "--provider-config",
        &endpoint,
        "--provider-config",
        "marketSecDes=Corp",
    ];
    command()
        .args([
            "registry",
            "search",
            "--seed",
            "seed.jsonl",
            "--seed-column",
            "query",
            "--rate-limit-ms",
            "1",
        ])
        .args(options)
        .assert()
        .success();
    served.join().unwrap();
    let replay = |profile: &str| {
        fs::write(
            root.join("profile.yml"),
            format!(
                "version: canon.openfigi.match_profile.v1\nseniority_tokens: [1L, 2L]\n{profile}"
            ),
        )
        .unwrap();
        command()
            .args([
                "registry",
                "search-evidence",
                "--observations",
                "filings.jsonl",
                "--profile",
                "profile.yml",
            ])
            .args(options)
            .assert()
    };
    for config in [
        "distinct_subtypes: [TERM, term]",
        "distinct_subtypes: [TERM, REV]\nsubtype_aliases: {TERM: [REV]}",
        "distinct_subtypes: [TERM, REV]\ndescriptor_subtypes: {TERM: [REV]}",
        "subtype_aliases: {A: [B], B: [C]}",
        "promotion: [month_boundary]",
    ] {
        replay(config).failure();
    }
    let report = |config: &str| -> Value {
        serde_json::from_slice(&replay(config).success().get_output().stdout).unwrap()
    };
    let standard = report("subtype_aliases: {DDTL: [DELAY-DRAW TERM]}");
    let preferred = report("prefer_proven_matches: true");
    let stub = preferred["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .find(|edge| edge["left"] == "stub")
        .unwrap();
    assert_eq!(stub["basis"]["figi"], "BBG01YGLKWH9");
    assert_eq!(stub["type"], "attribute_agreement");
    let same_month = report("promotion: [exact_day, same_month_year]");
    let matches = same_month["evidence"].as_array().unwrap();
    let rounded = matches
        .iter()
        .find(|edge| edge["left"] == "rounded")
        .unwrap();
    assert_eq!(rounded["basis"]["match_precision"], "same_month_year");
    assert_eq!(rounded["type"], "attribute_agreement");
    let configured = report(
        "distinct_subtypes: [TERM, REV, DDTL]\nsubtype_aliases: {TERM: [PIK TERM, UNITRANCHE PIK TERM], DDTL: [DELAY-DRAW TERM]}\nprefer_proven_matches: true\ncorroborate_sibling_tickers: true\nallow_clipped_issuer_tiers: true\npromotion: [exact_day, exact_month_year, month_end_rounding, day_within_4d]\n",
    );
    for (id, _, _, _, _, standard_status, configured_status, figi) in &cases {
        for (result, status) in [
            (&standard, standard_status),
            (&configured, configured_status),
        ] {
            let observed = result["matches"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["obs_id"] == *id)
                .unwrap();
            assert_eq!(
                observed["status"].as_str(),
                Some(*status),
                "{id}: {observed}"
            );
        }
        let asserted = configured["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|edge| edge["left"] == *id && edge["type"] != "context_candidate");
        assert_eq!(
            asserted.and_then(|edge| edge["basis"]["figi"].as_str()),
            *figi,
            "{id}"
        );
    }
    let evidence = configured["evidence"].as_array().unwrap();
    let sibling = evidence
        .iter()
        .find(|edge| edge["left"] == "sibling")
        .unwrap();
    assert_eq!(sibling["basis"]["issuer_sibling"]["figi"], "BBG01ZWHKKF5");
    assert_eq!(sibling["basis"]["issuer_sibling"]["page"], 1);
    let sibling_match = configured["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["obs_id"] == "sibling")
        .unwrap();
    let witness = sibling_match["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|candidate| candidate["record"]["figi"] == "BBG01ZWHKKF5")
        .unwrap();
    assert_eq!(
        sibling["basis"]["issuer_sibling"]["response_sha256"],
        witness["response_sha256"]
    );
    assert_ne!(
        sibling["basis"]["issuer_sibling"]["response_sha256"],
        sibling["basis"]["response_sha256"]
    );
    let rounded = evidence
        .iter()
        .find(|edge| edge["left"] == "rounded")
        .unwrap();
    assert_eq!(rounded["basis"]["match_precision"], "month_end_rounding");
    let perp = configured["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["obs_id"] == "perp")
        .unwrap();
    assert!(
        perp["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|candidate| candidate["record"]["figi"] == "BBG00GXJHCQ3"
                && candidate["reason"] == "maturity_mismatch")
    );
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
fn provider_dispatch_refuses_before_reading_inputs_or_exposing_credentials() {
    let dir = tempfile::tempdir().unwrap();
    for (operation, source, args) in [
        (
            "build",
            "openfigi-search",
            &[
                "build",
                "--seed",
                "missing.csv",
                "--seed-column",
                "cusip",
                "--output",
                "out",
                "--version",
                "1",
            ][..],
        ),
        (
            "capture",
            "openfigi",
            &[
                "search",
                "--seed",
                "missing.csv",
                "--seed-column",
                "query",
                "--cache",
                "cache",
            ][..],
        ),
        (
            "interpret",
            "mock",
            &[
                "search-evidence",
                "--observations",
                "missing.jsonl",
                "--profile",
                "missing.yaml",
                "--cache",
                "cache",
            ][..],
        ),
        (
            "capture",
            "unknown",
            &[
                "search",
                "--seed",
                "missing.csv",
                "--seed-column",
                "query",
                "--cache",
                "cache",
            ][..],
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_canon"))
            .current_dir(dir.path())
            .arg("registry")
            .args(args)
            .args([
                "--source",
                source,
                "--provider-config",
                "api_key=private-sentinel",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        for stream in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(stream).contains("private-sentinel"));
        }
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let refusal = &report["refusal"];
        assert_eq!(refusal["code"], "E_PARSE");
        assert_eq!(refusal["detail"]["provider"], source);
        assert_eq!(refusal["detail"]["operation"], operation);
        assert_eq!(refusal["detail"]["writes_performed"], false);
        if source == "unknown" {
            assert_eq!(
                refusal["detail"]["available_providers"],
                json!([
                    "frozen",
                    "gleif",
                    "mock",
                    "openfigi",
                    "openfigi-search",
                    "sec-edgar"
                ])
            );
            assert_eq!(
                refusal["next_command"],
                "canon registry providers --emit json"
            );
        } else {
            assert_eq!(
                refusal["next_command"],
                format!("canon registry provider-schema {source}")
            );
        }
    }
    assert!(!dir.path().join("cache").exists());
    assert!(!dir.path().join("out").exists());
}

#[test]
fn search_and_mapping_reject_each_others_options_before_input() {
    for args in [
        &[
            "registry",
            "build",
            "--source",
            "openfigi",
            "--seed",
            "missing.csv",
            "--seed-column",
            "cusip",
            "--output",
            "out",
            "--version",
            "1",
            "--provider-config",
            "max_pages=2",
        ][..],
        &[
            "registry",
            "search",
            "--seed",
            "missing.csv",
            "--seed-column",
            "query",
            "--cache",
            "cache",
            "--provider-config",
            "id_type=ID_ISIN",
        ][..],
    ] {
        let (code, output) = run_json(args);
        assert_eq!(code, 2);
        assert_eq!(output["refusal"]["code"], "E_PARSE");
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

mod frozen {
    use super::*;
    use canon::{registry::projection, witness::hash_bytes};
    use std::path::Path;

    fn jsonl(rows: &[Value]) -> String {
        rows.iter().map(|row| format!("{row}\n")).collect()
    }

    fn fixture(root: &Path, origins: Value, complete: bool) {
        let template: Value = serde_json::from_str(include_str!(
            "fixtures/providers/neutral-identity/manifest.json"
        ))
        .unwrap();
        let profile = json!({
            "version":"neutral.v1","scope":"subset-a","grain":"organisation","as_of":"2026-03-01",
            "package_bindings":template["package_bindings"],
            "projection":{"namespace":"cik","match_field":"company","surface_field":"name"}
        })
        .to_string();
        fs::write(root.join("profile.yaml"), &profile).unwrap();
        let mut raw = Vec::new();
        for (company, name, key) in [
            ("supported", "Provider", "0000000123"),
            ("ambiguous", "Rejected", "456"),
            ("ambiguous", "Provider", "789"),
            ("stale", "Old", "234"),
            ("vetoed", "Blocked", "345"),
            ("attribute", "Attribute", "567"),
            ("wrong", "Attribute", "678"),
            ("conflict", "Filing", "987"),
        ] {
            raw.push(json!({
                "record_id":format!("r{}",raw.len()+1),"company":company,"name":name,
                "identifier_namespace":"cik","identifier_value":key,
                "as_of":if company=="stale" {"2025-01-01"} else {"2026-03-01"},
                "veto":if company=="vetoed" {"true"} else {"false"}
            }));
        }
        let data = jsonl(&raw);
        fs::write(root.join("source.jsonl"), &data).unwrap();
        let digest = hash_bytes(data.as_bytes());
        let facts:Vec<_> = raw.iter().enumerate().map(|(i,row)| {
            let mut fields = row.clone();
            fields["value"] = row["identifier_value"].clone();
            json!({"fact_key":row["record_id"],"fact_schema":template["provider_manifest"]["mapping"]["fact_schema"],
                "fields":fields,"source_digest":digest,
                "locator":{"source_path":"source.jsonl","record_ordinal":i+1,"line_number":i+1,"field_path":"identifier_value"}})
        }).collect();
        let parts:Vec<_> = facts.chunks(4).enumerate().map(|(i,records)|{
            let path = format!("part-{i}.jsonl");
            let data = jsonl(records);
            fs::write(root.join(&path), &data).unwrap();
            json!({"path":path,"bytes":data.len(),"records":records.len(),"content_digest":hash_bytes(data.as_bytes())})
        }).collect();
        let input = json!({
            "version":canon::registry::frozen::INPUT_VERSION,"provider_manifest":template["provider_manifest"],
            "source_manifest":{"manifest_version":template["source_manifest_version"],"source_id":template["source_id"],
                "source_version":template["source_version"],"source_revision":template["source_revision"],
                "files":[{"path":"source.jsonl","media_type":template["source_media_type"],"content_digest":digest,"bytes":data.len()}]},
            "scope":"subset-a","grain":"organisation","as_of":"2026-03-01","complete":complete,
            "origin_ids":origins,"profile_version":"neutral.v1","profile_blake3":hash_bytes(profile.as_bytes()),
            "package_bindings":template["package_bindings"],"parts":parts
        });
        fs::write(root.join("input.json"), input.to_string()).unwrap();
    }

    fn filing(id: &str, origins: Value) -> Value {
        let mut row = json!({
            "obs_id":id,"entity_type":"organisation","surface":id,
            "attrs":{"company":id,"as_of":"2026-03-01"},"context":{"scope":"subset-a"},
            "source":{"channel":"filing","lineage":format!("filing:{id}"),"ancestry":{"status":"known","origin_source_ids":origins}}
        });
        if id == "supported" {
            row["surface"] = json!("Filing");
            row["keys"] = json!({"cik":"123"});
        }
        row
    }

    fn run(root: &Path, emit: &str, extra: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_canon"))
            .current_dir(root)
            .args([
                "registry",
                "search-evidence",
                "--observations",
                "filings.jsonl",
                "--profile",
                "profile.yaml",
                "--emit",
                emit,
            ])
            .args(extra)
            .output()
            .unwrap()
    }

    fn replay(root: &Path, emit: &str) -> Vec<u8> {
        let out = run(
            root,
            emit,
            &["--source", "frozen", "--input-manifest", "input.json"],
        );
        assert!(
            out.status.success(),
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    #[test]
    fn frozen_admission_binds_streams_and_excludes_rejected_hits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fixture(root, json!(["c"]), true);
        let mut rows: Vec<_> = [
            "supported",
            "ambiguous",
            "missing",
            "stale",
            "vetoed",
            "wrong",
            "conflict",
        ]
        .iter()
        .map(|id| filing(id, json!(["a", "b"])))
        .collect();
        rows[5]["keys"] = json!({"cik":"123"});
        let path = root.join("filings.jsonl");
        let original = jsonl(&rows);
        fs::write(&path, &original).unwrap();
        let report = replay(root, "json");
        let value: Value = serde_json::from_slice(&report).unwrap();
        assert_eq!(value["selected"], 1, "{value}");
        assert_eq!(
            value["withheld"],
            json!({"ambiguous":1,"missing":1,"stale":1,"vetoed":1,"key_mismatch":1,"surface_conflict":1})
        );
        assert_eq!(
            value["matches"][0]["alternatives"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let observations = replay(root, "observations");
        let evidence = replay(root, "evidence");
        for (name, stream) in [("observations", &observations), ("evidence", &evidence)] {
            assert_eq!(jsonl(value[name].as_array().unwrap()).as_bytes(), stream);
            assert_eq!(value["bindings"][name], hash_bytes(stream));
        }
        assert_eq!(value["evidence"][0]["type"], "same_key");
        assert_eq!(
            value["evidence"][0]["right"],
            value["observations"][0]["obs_id"]
        );
        assert_eq!(value["evidence"][0]["left"], "supported");
        assert_eq!(value["observations"][0]["keys"], json!({"cik":"123"}));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        let verify = |obs: &[u8], ev: &[u8]| {
            projection::verify(
                &root.join("input.json"),
                &root.join("profile.yaml"),
                &path,
                &report,
                obs,
                ev,
            )
        };
        verify(&observations, &evidence).unwrap();
        assert!(verify(&evidence, &observations).is_err());
        let mut injected = observations.clone();
        injected.extend_from_slice(b"{\"keys\":{\"cik\":\"456\"}}\n");
        assert!(verify(&injected, &evidence).is_err());
        rows.reverse();
        fs::write(&path, jsonl(&rows)).unwrap();
        assert!(verify(&observations, &evidence).is_err());
        assert_eq!(replay(root, "observations"), observations);
        assert_eq!(replay(root, "evidence"), evidence);
        fixture(root, json!(["c"]), false);
        let incomplete: Value = serde_json::from_slice(&replay(root, "json")).unwrap();
        assert_eq!(incomplete["withheld"]["incomplete"], rows.len());
        for mode in ["observations", "evidence"] {
            assert!(replay(root, mode).is_empty());
        }
    }

    #[test]
    fn frozen_origins_and_attribute_only_signals() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fixture(root, json!(["c"]), true);
        let path = root.join("filings.jsonl");
        let mut row = filing("supported", json!(["a", "b"]));
        let report = |rows: &[Value]| {
            fs::write(&path, jsonl(rows)).unwrap();
            serde_json::from_slice::<Value>(&replay(root, "json")).unwrap()
        };
        assert_eq!(report(std::slice::from_ref(&row))["selected"], 1);
        row["obs_id"] = json!("copied");
        row["source"]["lineage"] = json!("new-producer");
        row["source"]["content_hash"] = json!("new-receipt");
        let copied = report(&[row.clone(), filing("bridge", json!(["b", "c"]))]);
        assert_eq!(copied["withheld"]["shared_origin"], 1);
        assert_eq!(copied["observations"], json!([]));
        let mut wrong_grain = filing("supported", json!(["a"]));
        wrong_grain["entity_type"] = json!("person");
        assert_eq!(report(&[wrong_grain])["withheld"]["grain_mismatch"], 1);
        let mut wrong_scope = filing("supported", json!(["a"]));
        wrong_scope["context"]["scope"] = json!("different");
        assert_eq!(report(&[wrong_scope])["withheld"]["scope_mismatch"], 1);
        row["source"]["ancestry"] = json!({"status":"unknown","origin_source_ids":[]});
        assert_eq!(report(&[row])["withheld"]["unknown_ancestry"], 1);
        let attribute = report(&[filing("attribute", json!(["a"]))]);
        assert_eq!(attribute["evidence"][0]["type"], "attribute_agreement");
        assert_eq!(attribute["observations"][0]["keys"], json!({}));
        let collision = report(&[
            filing("attribute", json!(["a"])),
            filing("wrong", json!(["b"])),
        ]);
        assert_eq!(collision["withheld"]["surface_conflict"], 2);
        assert_eq!(collision["observations"], json!([]));
        assert_eq!(collision["evidence"], json!([]));
    }

    #[test]
    fn frozen_session_commit_closure_and_exact_replay() {
        for standalone in [true, false] {
            let mut baseline = None;
            for projected in [false, true] {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path();
                fixture(root, json!(["c"]), true);
                let rows: Vec<_> = [
                    "supported",
                    "ambiguous",
                    "missing",
                    "stale",
                    "vetoed",
                    "conflict",
                ]
                .iter()
                .map(|id| filing(id, json!(["a"])))
                .collect();
                fs::write(root.join("filings.jsonl"), jsonl(&rows)).unwrap();
                let command = |args: &[&str], code| {
                    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
                        .current_dir(root)
                        .args(args)
                        .output()
                        .unwrap();
                    assert_eq!(
                        output.status.code(),
                        Some(code),
                        "{args:?} {} {}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                    serde_json::from_slice::<Value>(&output.stdout).unwrap()
                };
                let report = replay(root, "json");
                let diagnostics: Value = serde_json::from_slice(&report).unwrap();
                let obs = replay(root, "observations");
                let evidence = replay(root, "evidence");
                projection::verify(
                    &root.join("input.json"),
                    &root.join("profile.yaml"),
                    &root.join("filings.jsonl"),
                    &report,
                    &obs,
                    &evidence,
                )
                .unwrap();
                fs::write(root.join("providers.jsonl"), obs).unwrap();
                fs::write(root.join("evidence.jsonl"), evidence).unwrap();
                fs::write(root.join("registries.yml"),"version: canon.session.registries.v1\nkinds:\n  organisation:\n    registry: registry\n    registry_id: firms\n    canonical_type: firm\n    prefix: ORG\n    zero_pad: 4\n    alias_file: aliases.json\n    key_file: keys.json\n").unwrap();
                let mut rules = canon::entity::session::rules::rules_template();
                if !standalone {
                    rules = rules.replace(
                        "mint_when_authoritative_key: true",
                        "mint_when_authoritative_key: false",
                    );
                }
                fs::write(root.join("rules.yaml"), rules).unwrap();
                command(
                    &[
                        "session",
                        "init",
                        "--goal",
                        "Frozen evidence",
                        "--work-dir",
                        "work",
                        "--registries",
                        "registries.yml",
                    ],
                    0,
                );
                let mut inputs = vec![("ingest", "filings.jsonl", rows.len())];
                if projected {
                    inputs.extend([
                        ("ingest", "providers.jsonl", 1),
                        ("assert", "evidence.jsonl", 1),
                    ]);
                }
                for (verb, file, count) in inputs {
                    let receipt = command(&["session", verb, "work", file], 0);
                    assert_eq!(receipt["accepted"], count, "{receipt}");
                    assert_eq!(receipt["rejected"], json!([]));
                }
                let solve = command(&["session", "solve", "work", "--rules", "rules.yaml"], 0);
                assert_eq!(solve["summary"]["dangling_evidence"], 0, "{solve}");
                assert_eq!(
                    solve["summary"]["accepted_tier_a"],
                    usize::from(projected || standalone)
                );
                let commit = || {
                    command(
                        &["session", "commit", "work", "--bump", "patch"],
                        i32::from(!standalone && !projected),
                    )
                };
                let committed = commit();
                let minted = committed["minted"].as_array().unwrap().len();
                assert_eq!(minted, usize::from(standalone || projected), "{committed}");
                if minted == 0 {
                    assert_eq!(committed["outcome"], "nothing_to_commit");
                    assert_eq!(committed["registries"][0]["changed_files"], json!([]));
                    continue;
                }
                let entry = &committed["registries"][0];
                assert_eq!(entry["closures"].as_array().unwrap().len(), 1);
                let exported = command(
                    &[
                        "session",
                        "export",
                        "work",
                        "--format",
                        "evidence-closure",
                        "--out",
                        "closures",
                    ],
                    0,
                );
                let closure = &exported["closures"][0];
                let directory = root
                    .join("closures")
                    .join(closure["directory"].as_str().unwrap());
                let records = fs::read_to_string(directory.join("observations.jsonl")).unwrap();
                assert!(records.contains("\"obs_id\":\"supported\""));
                if projected {
                    assert!(
                        records
                            .contains(diagnostics["observations"][0]["obs_id"].as_str().unwrap())
                    );
                    assert!(
                        records.contains(
                            diagnostics["observations"][0]["source"]["content_hash"]
                                .as_str()
                                .unwrap()
                        )
                    );
                }
                for rejected in ["456", "789", "Rejected", "Blocked", "Old"] {
                    assert!(!records.contains(rejected));
                }
                command(&["registry", "lint", "registry"], 0);
                let lookup = |surface: &str, code| {
                    fs::write(root.join("tape.csv"), format!("name\n{surface}\n")).unwrap();
                    command(
                        &[
                            "tape.csv",
                            "--registry",
                            "registry",
                            "--column",
                            "name",
                            "--no-witness",
                        ],
                        code,
                    )
                };
                let id = lookup("Filing", 0)["mappings"][0]["canonical_id"].clone();
                assert_eq!(lookup("123", 0)["mappings"][0]["canonical_id"], id);
                if projected {
                    assert_eq!(lookup("Provider", 0)["mappings"][0]["canonical_id"], id);
                }
                for rejected in ["Rejected", "456", "789", "Blocked", "Old"] {
                    assert_eq!(lookup(rejected, 1)["summary"]["unresolved"], 1);
                }
                let repeat = commit();
                assert_eq!(repeat["registries"][0]["changed_files"], json!([]));
                assert_eq!(
                    repeat["registries"][0]["base"],
                    repeat["registries"][0]["new"]
                );
                assert_eq!(lookup("Filing", 0)["mappings"][0]["canonical_id"], id);
                if !projected {
                    baseline = Some(id);
                } else if standalone {
                    assert_eq!(baseline.as_ref(), Some(&id));
                }
                eprintln!(
                    "standalone={standalone} projected={projected} selected={} withheld={} minted={minted} changed={} unresolved=5 rejected=0",
                    diagnostics["selected"],
                    diagnostics["withheld"],
                    entry["changed_files"].as_array().unwrap().len()
                );
            }
        }
    }

    #[test]
    fn frozen_refusals_are_structured_for_every_emit_mode() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fixture(root, json!(["c"]), true);
        fs::write(
            root.join("filings.jsonl"),
            jsonl(&[filing("supported", json!(["a"]))]),
        )
        .unwrap();
        let check = |args: &[&str], reason: &str| {
            for mode in ["json", "observations", "evidence"] {
                let out = run(root, mode, args);
                assert_eq!(out.status.code(), Some(2));
                let bytes = if mode == "json" {
                    assert!(out.stderr.is_empty());
                    out.stdout
                } else {
                    assert!(out.stdout.is_empty());
                    out.stderr
                };
                let report: Value = serde_json::from_slice(&bytes).unwrap();
                let refusal = &report["refusal"];
                assert_eq!(refusal["code"], "E_PARSE");
                assert_eq!(refusal["detail"]["reason"], reason, "{report}");
                assert_eq!(refusal["detail"]["writes_performed"], false);
                assert_eq!(
                    refusal["next_command"],
                    "canon registry search-evidence --help"
                );
            }
        };
        for args in [
            &[][..],
            &["--source", "frozen"],
            &["--input-manifest", "input.json"],
            &[
                "--source",
                "openfigi-search",
                "--cache",
                "cache",
                "--input-manifest",
                "input.json",
            ],
            &[
                "--source",
                "frozen",
                "--cache",
                "cache",
                "--input-manifest",
                "input.json",
            ],
            &[
                "--source",
                "frozen",
                "--input-manifest",
                "input.json",
                "--provider-config",
                "api_key=private",
            ],
        ] {
            check(args, "invalid_options");
        }
        let args = &["--source", "frozen", "--input-manifest", "input.json"];
        fs::write(root.join("profile.yaml"), "version: changed").unwrap();
        check(args, "compatibility_policy");
        fixture(root, json!(["c"]), true);
        let part = root.join("part-1.jsonl");
        let data = fs::read_to_string(&part)
            .unwrap()
            .replace("Blocked", "Altered");
        fs::write(part, data).unwrap();
        check(args, "digest_mismatch");
    }
}

fn provider_ids(catalog: &Value) -> Vec<&str> {
    catalog["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .map(|provider| provider["id"].as_str().expect("provider id"))
        .collect()
}
