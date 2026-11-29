#![forbid(unsafe_code)]

//! The in-memory API against the CLI, on the lookup fixtures.
//!
//! For each fixture the real binary exports a lookup snapshot and runs the
//! lookup; `canon::portable::lookup_snapshot_json` then answers the same input
//! from the snapshot alone, and the two answers must be equal. The same pure
//! source files build as the `canon-core` crate for wasm32; CI checks that
//! build, and a test here checks those files name no file system, database or
//! network API.

use canon::portable::{emit_observation_sidecar, lookup_snapshot_json, normalize_identifiers};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path)
}

/// A private copy of a fixture registry, so the test never writes to tests/.
fn registry_copy(root: &Path, name: &str) -> PathBuf {
    let from = fixture(&format!("registries/{name}"));
    let to = root.join(name);
    fs::create_dir_all(&to).expect("registry dir");
    for entry in fs::read_dir(&from).expect("fixture registry") {
        let entry = entry.expect("entry");
        if entry.file_name() != "_index.sqlite" {
            fs::copy(entry.path(), to.join(entry.file_name())).expect("copy");
        }
    }
    to
}

fn canon(args: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_canon"))
        .args(args)
        .output()
        .expect("canon runs");
    let value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "args={args:?} JSON stdout ({error}): stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap_or(-1), value)
}

fn p(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn export_snapshot(registry: &Path, out: &Path) -> String {
    let (code, exported) = canon(&[
        "registry",
        "export",
        "--format",
        "lookup-snapshot",
        "--registry",
        p(registry),
        "--out",
        p(out),
        "--emit",
        "json",
    ]);
    assert_eq!(code, 0, "{exported}");
    assert_eq!(exported["format"], "lookup-snapshot");
    fs::read_to_string(out).expect("snapshot file")
}

fn cli_lookup(input: &Path, registry: &Path, column: &str) -> Value {
    canon(&[
        p(input),
        "--registry",
        p(registry),
        "--column",
        column,
        "--explicit",
        "--plain-json-values",
    ])
    .1
}

/// The request the in-memory API takes for one input file. JSONL rows go in as
/// they are. A CSV column goes in as its cells; a fully blank CSV row is
/// dropped, as the CLI's CSV reader drops it.
fn request_for(input: &Path, column: &str) -> Value {
    let text = fs::read_to_string(input).expect("input");
    if input.extension().is_some_and(|ext| ext == "jsonl") {
        let rows = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).expect("row"))
            .collect::<Vec<_>>();
        return json!({"rows": rows, "column": column});
    }
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(text.as_bytes());
    let index = reader
        .headers()
        .expect("headers")
        .iter()
        .position(|header| header == column)
        .expect("column");
    let values = reader
        .records()
        .map(|record| record.expect("record"))
        .filter(|record| !record.iter().all(|field| field.trim().is_empty()))
        .map(|record| record.get(index).unwrap_or("").to_string())
        .collect::<Vec<_>>();
    json!({"values": values})
}

fn sorted(mut rows: Vec<Value>) -> Vec<Value> {
    rows.sort_by_key(|row| {
        (
            row["input"].as_str().map(str::to_string),
            row["reason"].as_str().map(str::to_string),
        )
    });
    rows
}

fn rows(value: &Value, field: &str) -> Vec<Value> {
    sorted(value[field].as_array().expect(field).clone())
}

fn assert_parity(input: &Path, registry: &Path, snapshot: &str, column: &str) -> Value {
    let cli = cli_lookup(input, registry, column);
    let name = input.display();
    let answer = lookup_snapshot_json(&request_for(input, column).to_string(), snapshot);
    if cli["outcome"] == "REFUSAL" {
        // The only refusal these fixtures reach is an input with no rows.
        assert_eq!(cli["refusal"]["code"], "E_EMPTY_INPUT", "{name}: {cli}");
        let error = answer.expect_err("the CLI refused");
        assert_eq!(error.code, "empty_input", "{name}");
        assert_eq!(error.message, cli["refusal"]["message"], "{name}");
        return cli;
    }
    let portable: Value =
        serde_json::from_str(&answer.unwrap_or_else(|error| panic!("{name}: {error}")))
            .expect("JSON");
    assert_eq!(portable["summary"], cli["summary"], "{name}");
    assert_eq!(
        rows(&portable, "mappings"),
        rows(&cli, "mappings"),
        "{name}"
    );
    assert_eq!(
        rows(&portable, "unresolved"),
        rows(&cli, "unresolved"),
        "{name}"
    );
    assert_eq!(portable["registry"]["id"], cli["registry"]["id"], "{name}");
    assert_eq!(
        portable["registry"]["version"], cli["registry"]["version"],
        "{name}"
    );
    cli
}

#[test]
fn snapshot_lookup_equals_cli_lookup_on_every_lookup_fixture() {
    let temp = TempDir::new().expect("tempdir");
    let registry = registry_copy(temp.path(), "cusip-isin");
    let snapshot = export_snapshot(&registry, &temp.path().join("cusip-isin.snapshot.json"));
    let mut resolved = 0;
    let mut unresolved = 0;
    let inputs = [
        "csv/all_resolved.csv",
        "csv/all_unresolved.csv",
        "csv/partial.csv",
        "csv/empty_values.csv",
        "csv/blank_rows.csv",
        "csv/header_only.csv",
        "jsonl/basic.jsonl",
        "jsonl/missing_fields.jsonl",
        "jsonl/mixed_types.jsonl",
        "jsonl/non_scalar.jsonl",
        "jsonl/null_fields.jsonl",
    ];
    let mut refused = 0;
    for input in inputs {
        let cli = assert_parity(&fixture(input), &registry, &snapshot, "cusip");
        if cli["outcome"] == "REFUSAL" {
            refused += 1;
            continue;
        }
        resolved += cli["summary"]["resolved"].as_u64().expect("resolved");
        unresolved += cli["summary"]["unresolved"].as_u64().expect("unresolved");
    }
    // The comparison is not vacuous: every outcome occurs across the fixtures.
    assert!(resolved >= 5 && unresolved >= 5, "{resolved} {unresolved}");
    assert_eq!(refused, 1, "header_only.csv");
}

#[test]
fn snapshot_lookup_reports_a_succession_as_the_cli_does() {
    let temp = TempDir::new().expect("tempdir");
    let registry = registry_copy(temp.path(), "counterparty");
    fs::write(
        registry.join("corrections.jsonl"),
        format!(
            "{}\n",
            json!({
                "op": "supersede",
                "superseded": "C-00012",
                "successor": "C-00099",
                "succession": "merged_into",
                "effective_date": "2026-03-01"
            })
        ),
    )
    .expect("corrections");
    let snapshot = export_snapshot(&registry, &temp.path().join("snapshot.json"));
    let input = temp.path().join("names.jsonl");
    fs::write(
        &input,
        "{\"name\":\"Wells Fargo\"}\n{\"name\":\" WFB \"}\n{\"name\":\"wells fargo\"}\n{\"name\":null}\n",
    )
    .expect("input");
    let cli = assert_parity(&input, &registry, &snapshot, "name");
    let superseded = cli["mappings"]
        .as_array()
        .expect("mappings")
        .iter()
        .filter(|mapping| mapping["succession"]["superseded_by"] == "C-00099")
        .count();
    assert_eq!(superseded, 2, "{cli}");
    assert_eq!(cli["summary"]["unresolved"], 2, "{cli}");
}

#[test]
fn the_snapshot_is_the_index_and_the_export_refuses_filters() {
    let temp = TempDir::new().expect("tempdir");
    let registry = registry_copy(temp.path(), "cusip-isin");
    let out = temp.path().join("snapshot.json");
    let snapshot: Value = serde_json::from_str(&export_snapshot(&registry, &out)).expect("JSON");
    assert_eq!(snapshot["version"], "canon.registry_lookup_snapshot.v1");
    assert_eq!(snapshot["registry"]["id"], "cusip-isin");
    assert_eq!(snapshot["scope_required"], false);
    let mut expected = 0;
    for file in ["cusip-to-isin.json", "cusip-to-ticker.json"] {
        let entries: Value =
            serde_json::from_str(&fs::read_to_string(registry.join(file)).expect("mapping file"))
                .expect("JSON");
        expected += entries.as_array().expect("entries").len();
    }
    assert_eq!(snapshot["entries"].as_array().unwrap().len(), expected);
    // Exporting twice writes the same bytes.
    let first = fs::read(&out).expect("first");
    export_snapshot(&registry, &out);
    assert_eq!(fs::read(&out).expect("second"), first);

    let filtered = temp.path().join("filtered.json");
    let (code, refusal) = canon(&[
        "registry",
        "export",
        "--format",
        "lookup-snapshot",
        "--registry",
        p(&registry),
        "--out",
        p(&filtered),
        "--canonical-type",
        "isin",
        "--emit",
        "json",
    ]);
    assert_eq!(code, 2, "{refusal}");
    assert_eq!(refusal["outcome"], "REFUSAL", "{refusal}");
    assert!(!filtered.exists());
}

#[test]
fn a_sidecar_built_from_a_snapshot_lookup_carries_ids_and_no_key_under_hmac() {
    let temp = TempDir::new().expect("tempdir");
    let registry = registry_copy(temp.path(), "cusip-isin");
    let snapshot = export_snapshot(&registry, &temp.path().join("snapshot.json"));

    let normalized: Value = serde_json::from_str(
        &normalize_identifiers(
            &json!({"items": [
                {"namespace": "cusip", "value": " 037833100 "},
                {"namespace": "cusip", "value": "594918104"},
                // Well-formed, and not in the fixture registry.
                {"namespace": "cusip", "value": "459200101"}
            ]})
            .to_string(),
        )
        .expect("normalize"),
    )
    .expect("JSON");
    let canonical = normalized["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            assert_eq!(item["valid"], true, "{item}");
            item["canonical"].as_str().unwrap().to_string()
        })
        .collect::<Vec<_>>();

    let looked_up: Value = serde_json::from_str(
        &lookup_snapshot_json(&json!({"values": canonical}).to_string(), &snapshot)
            .expect("lookup"),
    )
    .expect("JSON");
    let resolved = looked_up["mappings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mapping| {
            json!({
                "namespace": "cusip",
                "value": mapping["input"],
                "canonical_id": mapping["canonical_id"],
                "canonical_type": mapping["canonical_type"],
            })
        })
        .collect::<Vec<_>>();
    let unmatched = looked_up["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| json!({"namespace": "cusip", "value": row["input"]}))
        .collect::<Vec<_>>();
    assert_eq!((resolved.len(), unmatched.len()), (2, 1), "{looked_up}");

    let sidecar = emit_observation_sidecar(
        "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262",
        "holdings-tape.v1",
        &json!({"registry": looked_up["registry"], "resolved": resolved, "unmatched": unmatched})
            .to_string(),
        &json!({
            "mode": "hmac",
            "key_hex": "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f",
            "key_id": "k1"
        })
        .to_string(),
    )
    .expect("sidecar");
    // The key that matched nothing appears nowhere. The two that resolved are
    // not written as keys either, but this registry's ids are ISINs, which
    // contain the CUSIP: a resolved id says what the registry already holds.
    assert!(!sidecar.contains("459200101"), "{sidecar}");
    let sidecar: Value = serde_json::from_str(&sidecar).expect("JSON");
    for row in sidecar["resolved"]
        .as_array()
        .unwrap()
        .iter()
        .chain(sidecar["unmatched"].as_array().unwrap())
    {
        assert!(row.get("value").is_none(), "{row}");
        assert_eq!(row["token"].as_str().map(str::len), Some(64), "{row}");
    }
    assert_eq!(sidecar["version"], "canon.key_observation_sidecar.v1");
    assert_eq!(sidecar["registry"]["id"], "cusip-isin");
    assert_eq!(sidecar["summary"], json!({"resolved": 2, "unmatched": 1}));
    let ids = sidecar["resolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["canonical_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(ids.contains(&"US0378331005"), "{ids:?}");
}

/// The files `canon-core` builds for wasm32 name no file system, database,
/// network, process, environment or clock API. A wasm32 build would compile
/// `std::fs` and fail only when called, so the build alone does not show this.
#[test]
fn the_portable_sources_name_no_file_database_network_or_clock_api() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = fs::read_to_string(root.join("crates/canon-core/src/lib.rs")).expect("lib.rs");
    let mut files = Vec::new();
    for included in core
        .lines()
        .filter_map(|line| line.trim().strip_prefix("#[path = \"../../../"))
        .filter_map(|rest| rest.strip_suffix("\"]"))
    {
        let path = root.join(included);
        assert!(path.is_file(), "{included}");
        if path.file_name().is_some_and(|name| name == "mod.rs") {
            collect_rust_files(path.parent().expect("module dir"), &mut files);
        } else {
            files.push(path);
        }
    }
    assert!(files.len() >= 15, "{} files", files.len());
    let forbidden = [
        "std::fs",
        "fs::",
        "File::",
        "std::net",
        "std::process",
        "std::env",
        "std::time",
        "SystemTime",
        "Instant::",
        "rusqlite",
        "ureq",
        "chrono",
        "std::path",
        "std::thread",
        "unsafe ",
    ];
    for file in &files {
        let text = fs::read_to_string(file).expect("source");
        for (number, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for term in forbidden {
                assert!(
                    !code.contains(term),
                    "{}:{} uses {term}: {line}",
                    file.display(),
                    number + 1
                );
            }
        }
    }
    let manifest =
        fs::read_to_string(root.join("crates/canon-core/Cargo.toml")).expect("Cargo.toml");
    let dependencies = manifest
        .split("[dependencies]")
        .nth(1)
        .expect("dependencies")
        .lines()
        .filter_map(|line| line.split('=').next())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>();
    assert_eq!(dependencies, ["serde", "serde_json", "sha2", "rapidfuzz"]);
}

fn collect_rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("module dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_rust_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}
