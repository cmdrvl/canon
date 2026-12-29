#![forbid(unsafe_code)]

#[path = "support/provider_twins.rs"]
mod twins;

#[path = "../src/provider_sdk.rs"]
mod provider_sdk;

use provider_sdk::{
    DeclaredSourceFile, FrozenSourceBundle, FrozenSourceFile, FrozenSourceManifest,
    FrozenSourceProvider, ProviderCheckpoint, ProviderFactRecord, ProviderManifest,
    ProviderMaterializationDraft, ProviderSdkError, ProviderSdkErrorCode, ProviderSdkResult,
    SourceRecordLocator, provider_manifest_schema_version, run_provider_conformance, semantic_diff,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const PROVIDER_SDK_DOC: &str = include_str!("../docs/PROVIDER_SDK.md");
const PROVIDER_SDK_SOURCE: &str = include_str!("../src/provider_sdk.rs");
const SCHEMA_JSON: &str = include_str!("../schemas/canon.provider.manifest.v1.schema.json");
const FIXTURE_MANIFEST_JSON: &str =
    include_str!("fixtures/providers/neutral-identity/manifest.json");
const FIXTURE_SOURCE_JSONL: &str = include_str!("fixtures/providers/neutral-identity/source.jsonl");
const EXPECTED_FACTS_JSON: &str =
    include_str!("fixtures/providers/neutral-identity/expected_facts.json");

mod portable {
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        env, fs,
        path::{Path, PathBuf},
        process::Command,
    };

    const INVENTORY: &[u8] =
        include_bytes!("fixtures/providers/neutral-identity/portable/inventory.json");

    fn digest(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    struct Runner {
        binary: PathBuf,
        cwd: PathBuf,
        home: PathBuf,
        bundle: PathBuf,
        proxy: Option<String>,
    }

    impl Runner {
        fn command(&self, args: &[&str], code: i32) -> Vec<u8> {
            let timed = cfg!(target_os = "macos") && args.starts_with(&["session", "solve"]);
            let mut command = if timed {
                let mut command = Command::new("/usr/bin/time");
                command.arg("-l").arg(&self.binary);
                command
            } else {
                Command::new(&self.binary)
            };
            command.env_clear().env("HOME", &self.home);
            if let Some(proxy) = &self.proxy {
                for variable in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
                    command.env(variable, proxy);
                }
            }
            let out = command.current_dir(&self.cwd).args(args).output().unwrap();
            if timed && out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let rss = stderr
                    .lines()
                    .find(|line| line.contains("maximum resident set size"))
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap();
                assert!(rss > 0);
                println!("session solve peak_rss_bytes={rss}");
            }
            assert_eq!(
                out.status.code(),
                Some(code),
                "{args:?} exit {:?} {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout)
            );
            if args[0] == "registry" && args[1] == "search-evidence" {
                assert!(out.stderr.is_empty(), "unexpected projection diagnostic");
            }
            out.stdout
        }

        fn search(&self, mode: &str, code: i32) -> Vec<u8> {
            let file = |name: &str| self.bundle.join(name).to_str().unwrap().to_owned();
            self.command(
                &[
                    "registry",
                    "search-evidence",
                    "--source",
                    "frozen",
                    "--input-manifest",
                    &file("input.json"),
                    "--profile",
                    &file("profile.yaml"),
                    "--observations",
                    &file("filings.jsonl"),
                    "--emit",
                    mode,
                ],
                code,
            )
        }

        fn replay(&self, expected: &Value) -> (Value, Vec<u8>, Vec<u8>) {
            let report: Value = serde_json::from_slice(&self.search("json", 0)).unwrap();
            assert_eq!(report["version"], expected["report"]);
            assert_eq!(report["selected"], expected["selected"]);
            assert_eq!(report["withheld"], expected["withheld"]);
            assert_eq!(report["matches"][1]["filing"], expected["competitor"]);
            assert_eq!(
                report["matches"][1]["alternatives"]
                    .as_array()
                    .unwrap()
                    .len(),
                expected["competitor_count"]
            );
            let obs = &report["observations"][0];
            assert_eq!(obs["surface"], expected["provider_surface"]);
            assert_eq!(
                obs["keys"]["id.synthetic.external"],
                expected["provider_key"]
            );
            assert_eq!(obs["source"]["raw_locator"], expected["locator"]);
            assert_eq!(report["evidence"][0]["type"], "same_key");
            assert_eq!(report["evidence"][0]["left"], expected["filing"]);
            assert_eq!(report["evidence"][0]["right"], obs["obs_id"]);
            for name in ["observations", "evidence"] {
                let data = self.search(name, 0);
                let rows: Vec<Value> = std::str::from_utf8(&data)
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                assert_eq!(json!(rows), report[name]);
                assert_eq!(
                    report["bindings"][name],
                    format!("blake3:{}", blake3::hash(&data))
                );
                fs::write(self.cwd.join(format!("{name}.jsonl")), data).unwrap();
            }
            for (name, path) in [
                ("input_manifest", "input.json"),
                ("profile", "profile.yaml"),
                ("filings", "filings.jsonl"),
            ] {
                let bytes = fs::read(self.bundle.join(path)).unwrap();
                assert_eq!(
                    report["bindings"][name],
                    format!("blake3:{}", blake3::hash(&bytes))
                );
            }
            fs::write(self.cwd.join("registries.yml"),"version: canon.session.registries.v1\nkinds:\n  organisation:\n    registry: registry\n    registry_id: firms\n    canonical_type: firm\n    prefix: ORG\n    zero_pad: 4\n    alias_file: aliases.json\n").unwrap();
            fs::write(self.cwd.join("rules.yml"),"version: canon.entity.session.rules.v1\nkeys:\n  id.synthetic.external: {authoritative: true, single_valued: true}\ntier_a:\n  evidence_types: [same_key, asserted_alias]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 2\n  min_distinct_lineages: 2\nstandalone:\n  mint_when_authoritative_key: true\n").unwrap();
            self.command(
                &[
                    "session",
                    "init",
                    "--goal",
                    "Independent producer",
                    "--work-dir",
                    "work",
                    "--registries",
                    "registries.yml",
                ],
                0,
            );
            for (verb, file, count) in [
                ("ingest", self.bundle.join("filings.jsonl"), 2),
                ("ingest", "observations.jsonl".into(), 1),
                ("assert", "evidence.jsonl".into(), 1),
            ] {
                let receipt: Value = serde_json::from_slice(
                    &self.command(&["session", verb, "work", file.to_str().unwrap()], 0),
                )
                .unwrap();
                assert_eq!(receipt["accepted"], count);
                assert_eq!(receipt["rejected"], json!([]));
            }
            let solve: Value = serde_json::from_slice(
                &self.command(&["session", "solve", "work", "--rules", "rules.yml"], 0),
            )
            .unwrap();
            assert_eq!(solve["summary"]["dangling_evidence"], 0);
            let commit: Value = serde_json::from_slice(
                &self.command(&["session", "commit", "work", "--bump", "patch"], 0),
            )
            .unwrap();
            assert_eq!(commit["minted"].as_array().unwrap().len(), 1);
            let exported: Value = serde_json::from_slice(&self.command(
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
            ))
            .unwrap();
            let closure = exported["closures"][0]["directory"].as_str().unwrap();
            let records = fs::read(
                self.cwd
                    .join("closures")
                    .join(closure)
                    .join("observations.jsonl"),
            )
            .unwrap();
            let text = std::str::from_utf8(&records).unwrap();
            for field in [
                &expected["filing"],
                &obs["obs_id"],
                &obs["source"]["content_hash"],
                &obs["source"]["locator"],
            ] {
                assert!(text.contains(field.as_str().unwrap()));
            }
            assert!(!text.contains("beta-001"));
            self.command(&["registry", "lint", "registry"], 0);
            fs::write(
                self.cwd.join("tape.csv"),
                "name\nAlpha Research Collective\nBeta Analysis Bureau\n",
            )
            .unwrap();
            let lookup = || {
                self.command(
                    &[
                        "tape.csv",
                        "--registry",
                        "registry",
                        "--column",
                        "name",
                        "--explicit",
                        "--plain-json-values",
                        "--no-witness",
                    ],
                    1,
                )
            };
            let first = lookup();
            assert_eq!(first, lookup());
            let mapping: Value = serde_json::from_slice(&first).unwrap();
            assert_eq!(mapping["summary"], expected["lookup"]);
            assert_eq!(
                mapping["mappings"][0]["input"],
                expected["provider_surface"]
            );
            println!(
                "selected={} withheld={} minted=1 lookup={}",
                report["selected"], report["withheld"], mapping["summary"]
            );
            (report, records, first)
        }

        fn refuse(&self, expected: &Value, case: &str) {
            let report: Value = serde_json::from_slice(&self.search("json", 2)).unwrap();
            let refusal = &report["refusal"];
            assert_eq!(refusal["code"], "E_PARSE");
            assert_eq!(refusal["detail"]["reason"], expected["refusals"][case]);
            assert_eq!(refusal["detail"]["writes_performed"], false);
            assert_eq!(
                refusal["next_command"],
                "canon registry search-evidence --help"
            );
            assert!(!self.cwd.join("registry").exists());
            println!("{case} exit=2 reason={}", refusal["detail"]["reason"]);
        }
    }

    #[test]
    fn sec_edgar_shortlist_replays_only_current_grounded_names() {
        use std::io::Write;
        let proxy = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let runner = Runner {
            binary: env!("CARGO_BIN_EXE_canon").into(),
            cwd: root.to_owned(),
            home: root.join("empty home"),
            bundle: root.to_owned(),
            proxy: Some(format!("http://{}", proxy.server_addr())),
        };
        fs::create_dir(&runner.home).unwrap();
        fs::create_dir(root.join("index")).unwrap();
        let pin = |data: &[u8]| format!("blake3:{}", blake3::hash(data));
        let companies = json!({"fields":["cik","name","ticker","exchange"],"data":[
            [123,"First Firm","ZZZ","NYSE"], [456,"Second Firm","ZZZ","NYSE"],
            [777,"Shared","A","NYSE"], [888,"Shared","B","NYSE"], [999,"Other","C","NYSE"]
        ]})
        .to_string();
        let lookup = b"First Firm:0000000123:\nSecond Firm:0000000456:\nShared:0000000777:\nShared:0000000888:\nOther:0000000999:\nCaf\xe9:0000000999:\n";
        fs::write(root.join("index/company_tickers_exchange.json"), &companies).unwrap();
        fs::write(root.join("index/cik-lookup-data.txt"), lookup).unwrap();
        let entity = |key: &str, name: &str, state: &str, from: &str, to: &str| {
            json!({
                "cik":key,"name":name,"stateOfIncorporation":state,"entityType":"operating",
                "sic":"1234","sicDescription":"Goods","ein":"ID-98765",
                "formerNames":[{"name":"Historic","from":from,"to":to}],
                "tickers":["ZZZ"],"exchanges":["NYSE"],"filings":{"recent":{"private":"excluded"}},"xbrl":"excluded"
            })
        };
        let first = entity("0000000123", "First Firm", "DE", "2020-01-01", "2021-01-01");
        let mut second = entity(
            "456",
            "Second Firm",
            "DE",
            "2022-01-01T00:00:00.000Z",
            "2023-01-01T00:00:00.000Z",
        );
        second["ein"] = Value::Null;
        second["exchanges"] = json!([null]);
        second["formerNames"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"Erroneous","from":"2022-01-01","to":"2022-01-01"}));
        second["formerNames"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"Second Firm","from":"2019-01-01","to":"2022-01-01"}));
        let mut entries = vec![
            ("CIK0000000123.json", first.clone()),
            ("CIK0000000456.json", second.clone()),
            (
                "CIK0000000777.json",
                entity("777", "Shared", "DE", "2020-01-01", "2021-01-01"),
            ),
            (
                "CIK0000000888.json",
                entity("888", "Shared", "DE", "2020-01-01", "2021-01-01"),
            ),
            (
                "CIK0000000999.json",
                entity("999", "Other", "NY", "2020-01-01", "2021-01-01"),
            ),
            ("CIK0000000111.json", json!("unselected")),
        ];
        let zip = |entries: &[(&str, Value)]| {
            let mut archive = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (name, row) in entries {
                archive
                    .start_file(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                archive.write_all(row.to_string().as_bytes()).unwrap();
            }
            archive.finish().unwrap().into_inner()
        };
        let raw = zip(&entries);
        let local = |day: &str, archive: &[u8]| {
            let profile =
                json!({"version":"canon.sec_edgar.match_profile.v1","grain":"organisation",
                "scope":"cohort","as_of":day,"jurisdictions":["DE"],"sic":["1234"]})
                .to_string();
            let manifest = json!({"version":"canon.sec_edgar.snapshot.v1","scope":"cohort","as_of":day,
                "profile_blake3":pin(profile.as_bytes()),"origin_ids":["submissions"],"index_dir":"index",
                "submissions_zip":"submissions.zip","ciks":["123","0000000456","999"],"names":["Shared"],
                "files":{"index/company_tickers_exchange.json":pin(companies.as_bytes()),
                    "index/cik-lookup-data.txt":pin(lookup),"submissions.zip":pin(archive)}});
            fs::write(root.join("submissions.zip"), archive).unwrap();
            fs::write(root.join("profile.yaml"), profile).unwrap();
            fs::write(root.join("input.json"), manifest.to_string()).unwrap();
        };
        let refresh = |db: &str, exit| {
            serde_json::from_slice::<Value>(&runner.command(
                &[
                    "registry",
                    "provider-index",
                    "--database",
                    db,
                    "--input-manifest",
                    "input.json",
                    "--profile",
                    "profile.yaml",
                ],
                exit,
            ))
            .unwrap()
        };
        let filing = |id: &str, key: &str, day: &str, origin: &str| {
            json!({
                "obs_id":id,"entity_type":"organisation","surface":format!("Filing {id}"),"keys":{"cik":key},
                "attrs":{"as_of":day},"context":{"scope":"cohort"},
                "source":{"channel":"filing","id":origin,"ancestry":{"status":"known","origin_source_ids":[origin]}}
            })
        };
        let search = |db: &str, pin: &str, mode: &str, exit| {
            runner.command(
                &[
                    "registry",
                    "search-evidence",
                    "--source",
                    "sec-edgar",
                    "--profile",
                    "profile.yaml",
                    "--cache",
                    db,
                    "--provider-config",
                    &format!("snapshot={pin}"),
                    "--observations",
                    "filings.jsonl",
                    "--emit",
                    mode,
                ],
                exit,
            )
        };
        for (day, expected) in [
            ("2019-12-31", false),
            ("2020-01-01", true),
            ("2020-12-31", true),
            ("2021-01-01", false),
            ("2021-01-02", false),
            ("2022-01-01", false),
            ("2022-12-31", false),
            ("2023-01-01", false),
            ("2023-01-02", false),
        ] {
            local(day, &raw);
            let db = format!("{day}.sqlite");
            let snapshot = refresh(&db, 0);
            assert_eq!(snapshot["changed_records"], 5);
            let snapshot_id = snapshot["snapshot"].as_str().unwrap();
            let rows = [
                filing("a", "0000000123", day, "independent"),
                filing("b", "456", day, "independent"),
                filing("c", "777", day, "independent"),
                filing("d", "999", day, "independent"),
                filing("e", "123", day, "submissions"),
                filing("f", "123", "2010-01-01", "independent"),
                filing("g", "0000000000", day, "independent"),
            ];
            let lines: String = rows.iter().map(|row| format!("{row}\n")).collect();
            fs::write(root.join("filings.jsonl"), lines).unwrap();
            let bytes = search(&db, snapshot_id, "json", 0);
            assert_eq!(bytes, search(&db, snapshot_id, "json", 0));
            let report: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(report["selected"], 2);
            assert_eq!(
                report["withheld"],
                json!({"ambiguous_name":1,"jurisdiction_mismatch":1,"shared_origin":1,"stale":1,"invalid_cik":1})
            );
            let alternative = &report["matches"][0]["alternatives"][0];
            assert_eq!(alternative["cik"], "123");
            assert_eq!(alternative["wire_cik"], "0000000123");
            assert_eq!(alternative["formerNames"][0]["active"], expected);
            assert_eq!(
                alternative["formerNames"][0]["name_source"]["field_path"],
                "/formerNames/0/name"
            );
            assert_eq!(alternative["source"]["member"], "CIK0000000123.json");
            assert_eq!(alternative["source"]["record_ordinal"], 1);
            assert_eq!(alternative["source"]["source_digest"], pin(&raw));
            assert_eq!(alternative["fields"]["sicDescription"]["value"], "Goods");
            assert_eq!(alternative["tickers"][0]["exchange"], "NYSE");
            assert_eq!(alternative["reused_ticker"], true);
            let other = &report["matches"][1]["alternatives"][0];
            assert_eq!(other["formerNames"][1]["active"], false);
            assert_eq!(other["formerNames"][1]["reason"], "invalid_period");
            assert!(other["tickers"][0]["exchange"].is_null());
            assert!(other["fields"]["ein"].is_null());
            assert_eq!(
                report["matches"][1]["alternatives"][0]["formerNames"][0]["active"],
                ("2022-01-01".."2023-01-01").contains(&day)
            );
            assert!(!report.to_string().contains("excluded"));
            if day != "2022-01-01" {
                continue;
            }
            fs::rename(root.join("submissions.zip"), root.join("offline.zip")).unwrap();
            assert_eq!(search(&db, snapshot_id, "json", 0), bytes);
            let selected: String = rows[..2].iter().map(|r| format!("{r}\n")).collect();
            fs::write(root.join("filings.jsonl"), selected).unwrap();
            for mode in ["observations", "evidence"] {
                fs::write(
                    root.join(format!("{mode}.jsonl")),
                    search(&db, snapshot_id, mode, 0),
                )
                .unwrap();
            }
            fs::write(root.join("rules.yml"),"version: canon.entity.session.rules.v1\nkeys:\n  authoritative: [cik]\ntier_a:\n  evidence_types: [same_key, asserted_alias]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 2\n  min_distinct_lineages: 2\nstandalone:\n  mint_when_authoritative_key: true\n").unwrap();
            fs::write(
                root.join("tape.csv"),
                "name\nFirst Firm\nSecond Firm\nFiling a\nFiling b\nHistoric\nZZZ\nID-98765\n",
            )
            .unwrap();
            let lookup = || {
                runner.command(
                    &[
                        "tape.csv",
                        "--registry",
                        "registry",
                        "--column",
                        "name",
                        "--explicit",
                        "--plain-json-values",
                        "--no-witness",
                    ],
                    1,
                )
            };
            let mut original = None;
            for work in ["today", "tomorrow"] {
                if work == "today" {
                    runner.command(
                        &[
                            "session",
                            "init",
                            "--goal",
                            "SEC identity",
                            "--work-dir",
                            work,
                            "--registry",
                            "registry",
                            "--registry-id",
                            "firms",
                            "--prefix",
                            "ORG",
                            "--zero-pad",
                            "3",
                        ],
                        0,
                    );
                } else {
                    runner.command(
                        &[
                            "session",
                            "init",
                            "--goal",
                            "SEC identity",
                            "--work-dir",
                            work,
                            "--registry",
                            "registry",
                            "--registry-id",
                            "firms",
                        ],
                        0,
                    );
                }
                for (verb, file) in [
                    ("ingest", "filings.jsonl"),
                    ("ingest", "observations.jsonl"),
                    ("assert", "evidence.jsonl"),
                ] {
                    runner.command(&["session", verb, work, file], 0);
                }
                runner.command(&["session", "solve", work, "--rules", "rules.yml"], 0);
                runner.command(
                    &["session", "commit", work, "--bump", "patch"],
                    i32::from(work == "tomorrow"),
                );
                if work == "today" {
                    runner.command(
                        &[
                            "session",
                            "export",
                            work,
                            "--format",
                            "evidence-closure",
                            "--out",
                            "closures",
                        ],
                        0,
                    );
                }
                let mapping: Value = serde_json::from_slice(&lookup()).unwrap();
                assert_eq!(
                    mapping["summary"],
                    json!({"resolved":4,"unresolved":3,"total":7})
                );
                let ids: std::collections::BTreeMap<_, _> = mapping["mappings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| {
                        (
                            m["input"].as_str().unwrap().to_owned(),
                            m["canonical_id"].clone(),
                        )
                    })
                    .collect();
                assert_eq!(ids["First Firm"], ids["Filing a"]);
                assert_eq!(ids["Second Firm"], ids["Filing b"]);
                assert_ne!(ids["First Firm"], ids["Second Firm"]);
                let unresolved: std::collections::BTreeSet<_> = mapping["unresolved"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["input"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    unresolved,
                    std::collections::BTreeSet::from(["Historic", "ZZZ", "ID-98765"])
                );
                if let Some(first) = &original {
                    assert_eq!(&ids, first);
                }
                original = Some(ids);
            }
            println!(
                "sec-edgar entities={} filings={} selected={} withheld={} published={} failures=0",
                snapshot["changed_records"],
                rows.len(),
                report["selected"],
                report["withheld"],
                original
                    .as_ref()
                    .unwrap()
                    .values()
                    .map(|id| id.as_str().unwrap())
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
            );
        }
        local("2022-01-01", &raw);
        let matching = [
            filing("a", "0000000123", "2022-01-01", "independent"),
            filing("b", "456", "2022-01-01", "independent"),
        ];
        fs::write(
            root.join("filings.jsonl"),
            matching
                .iter()
                .map(|row| format!("{row}\n"))
                .collect::<String>(),
        )
        .unwrap();
        let mut local_manifest: Value =
            serde_json::from_slice(&fs::read(root.join("input.json")).unwrap()).unwrap();
        local_manifest
            .as_object_mut()
            .unwrap()
            .remove("submissions_zip");
        local_manifest["files"]
            .as_object_mut()
            .unwrap()
            .remove("submissions.zip");
        local_manifest["submissions_dir"] = json!("entities");
        fs::create_dir(root.join("entities")).unwrap();
        for (name, entity) in &entries[..5] {
            let path = format!("entities/{name}");
            let bytes = entity.to_string();
            fs::write(root.join(&path), &bytes).unwrap();
            local_manifest["files"][path] = json!(pin(bytes.as_bytes()));
        }
        fs::write(root.join("input.json"), local_manifest.to_string()).unwrap();
        let directory = refresh("directory.sqlite", 0);
        let snapshot = directory["snapshot"].as_str().unwrap();
        let from_files = search("directory.sqlite", snapshot, "json", 0);
        let report: Value = serde_json::from_slice(&from_files).unwrap();
        assert_eq!(report["selected"], 2);
        let mut historic = filing("historical", "123", "2022-01-01", "independent");
        historic["surface"] = json!("Historic");
        let mut current = filing("current", "456", "2022-01-01", "independent");
        current["surface"] = json!("Second Firm");
        let mut missing = filing("missing", "123", "2022-01-01", "independent");
        missing["keys"] = json!({});
        missing["surface"] = json!("Shared");
        let before = fs::read(root.join("filings.jsonl")).unwrap();
        fs::write(
            root.join("filings.jsonl"),
            format!("{historic}\n{current}\n{missing}\n"),
        )
        .unwrap();
        let names: Value =
            serde_json::from_slice(&search("directory.sqlite", snapshot, "json", 0)).unwrap();
        assert_eq!(names["selected"], 1);
        assert_eq!(names["matches"][0]["filing"], "current");
        assert_eq!(
            names["matches"][2]["alternatives"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            names["withheld"],
            json!({"historical_or_non_identity_surface":1,"ambiguous_name":1})
        );
        fs::write(root.join("filings.jsonl"), before).unwrap();
        assert_eq!(
            report["matches"][0]["alternatives"][0]["source"]["source_path"],
            "entities/CIK0000000123.json"
        );
        let profile = fs::read_to_string(root.join("profile.yaml")).unwrap();
        fs::write(root.join("profile.yaml"), profile.replace("DE", "NY")).unwrap();
        assert!(
            !String::from_utf8(search("directory.sqlite", snapshot, "json", 2))
                .unwrap()
                .contains("ID-98765")
        );
        fs::write(root.join("profile.yaml"), profile).unwrap();
        fs::write(root.join("entities/CIK0000000123.json"), b"{}").unwrap();
        refresh("directory.sqlite", 2);
        assert_eq!(search("directory.sqlite", snapshot, "json", 0), from_files);

        // Feed identical source rows through the portable fact envelope.
        let mut input: Value = serde_json::from_str(include_str!(
            "fixtures/providers/neutral-identity/portable/input.json"
        ))
        .unwrap();
        let mut profile: Value = serde_json::from_str(include_str!(
            "fixtures/providers/neutral-identity/portable/profile.yaml"
        ))
        .unwrap();
        profile["version"] = json!("canon.sec_edgar.match_profile.v1");
        profile["scope"] = json!("cohort");
        profile["as_of"] = json!("2022-01-01");
        profile["projection"] =
            json!({"namespace":"cik","match_field":"cik","surface_field":"name"});
        profile["jurisdictions"] = json!(["DE"]);
        profile["sic"] = json!(["1234"]);
        let policy = profile.to_string();
        input["scope"] = profile["scope"].clone();
        input["as_of"] = profile["as_of"].clone();
        input["profile_version"] = profile["version"].clone();
        input["profile_blake3"] = json!(pin(policy.as_bytes()));
        input["origin_ids"] = json!(["submissions"]);
        input["provider_manifest"]["provider_id"] = json!("pkg.sec_offline");
        input["provider_manifest"]["mapping"]["fact_schema"] = json!("canon.sec_edgar.entity.v1");
        let mut source = String::new();
        let mut facts = Vec::new();
        for (i, (_, entity)) in entries[..2].iter().enumerate() {
            let mut raw = entity.clone();
            raw["identifier_namespace"] = json!("cik");
            raw["as_of"] = profile["as_of"].clone();
            raw["veto"] = json!("false");
            source.push_str(&format!("{raw}\n"));
            let mut fields = json!({"cik":raw["cik"],"name":raw["name"],"as_of":raw["as_of"],
                "identifier_namespace":"cik","veto":"false","value":raw["cik"]});
            fields["record_id"] = json!(format!("firm-{i}"));
            facts.push(json!({"fact_key":fields["record_id"],"fact_schema":"canon.sec_edgar.entity.v1","fields":fields,
                "locator":{"source_path":"source.jsonl","record_ordinal":i+1,"line_number":i+1,"field_path":"cik"}}));
        }
        let source_pin = pin(source.as_bytes());
        let mut part = String::new();
        for mut fact in facts {
            fact["source_digest"] = json!(source_pin);
            part.push_str(&format!("{fact}\n"));
        }
        input["source_manifest"]["files"][0]["bytes"] = json!(source.len());
        input["source_manifest"]["files"][0]["content_digest"] = json!(source_pin);
        input["parts"] = json!([{"path":"facts.jsonl","records":2,"bytes":part.len(),"content_digest":pin(part.as_bytes())}]);
        for (path, content) in [
            ("input.json", input.to_string()),
            ("source.jsonl", source),
            ("facts.jsonl", part),
            ("profile.yaml", policy),
        ] {
            fs::write(root.join(path), content).unwrap();
        }
        let portable = |exit| {
            runner.command(
                &[
                    "registry",
                    "search-evidence",
                    "--source",
                    "sec-edgar",
                    "--profile",
                    "profile.yaml",
                    "--input-manifest",
                    "input.json",
                    "--observations",
                    "filings.jsonl",
                ],
                exit,
            )
        };
        let report: Value = serde_json::from_slice(&portable(0)).unwrap();
        assert_eq!(report["selected"], 2);
        let generic = runner.command(
            &[
                "registry",
                "search-evidence",
                "--source",
                "frozen",
                "--input-manifest",
                "input.json",
                "--observations",
                "filings.jsonl",
                "--profile",
                "profile.yaml",
            ],
            0,
        );
        assert_eq!(generic, portable(0));
        let mut restricted: Value =
            serde_json::from_slice(&fs::read(root.join("profile.yaml")).unwrap()).unwrap();
        restricted["jurisdictions"] = json!(["NY"]);
        let policy = restricted.to_string();
        let mut altered = input.clone();
        altered["profile_blake3"] = json!(pin(policy.as_bytes()));
        fs::write(root.join("input.json"), altered.to_string()).unwrap();
        fs::write(root.join("profile.yaml"), policy).unwrap();
        let bad: Value = serde_json::from_slice(&runner.command(
            &[
                "registry",
                "search-evidence",
                "--source",
                "frozen",
                "--input-manifest",
                "input.json",
                "--observations",
                "filings.jsonl",
                "--profile",
                "profile.yaml",
            ],
            0,
        ))
        .unwrap();
        assert_eq!(bad["withheld"]["jurisdiction_mismatch"], 2);
        assert_eq!(bad["selected"], 0);
        fs::write(root.join("input.json"), input.to_string()).unwrap();
        fs::write(root.join("profile.yaml"), profile.to_string()).unwrap();
        assert_eq!(
            report["matches"][1]["alternatives"][0]["formerNames"][0]["active"],
            true
        );
        let indexed = refresh("portable.sqlite", 0);
        let cached: Value = serde_json::from_slice(&search(
            "portable.sqlite",
            indexed["snapshot"].as_str().unwrap(),
            "json",
            0,
        ))
        .unwrap();
        assert_eq!(report["matches"], cached["matches"]);
        let part = fs::read_to_string(root.join("facts.jsonl")).unwrap();
        fs::write(
            root.join("facts.jsonl"),
            part.replace("First Firm", "Stale Firm"),
        )
        .unwrap();
        portable(2);
        fs::write(root.join("facts.jsonl"), part).unwrap();
        input["complete"] = json!(false);
        fs::write(root.join("input.json"), input.to_string()).unwrap();
        assert!(!String::from_utf8(portable(2)).unwrap().contains("ID-98765"));

        let fail = |bytes: &[u8]| {
            local("2026-01-01", bytes);
            let error = refresh("rejected.sqlite", 2);
            assert!(!error.to_string().contains("ID-98765"));
        };
        entries[0].1["cik"] = json!("456");
        fail(&zip(&entries));
        entries[0].1["cik"] = json!("0000000000");
        fail(&zip(&entries));
        entries[0].1 = first;
        entries[0].1["name"] = json!(" Second Firm ");
        local("2022-01-01", &zip(&entries));
        let ambiguous = refresh("ambiguous.sqlite", 0);
        let review: Value = serde_json::from_slice(&search(
            "ambiguous.sqlite",
            ambiguous["snapshot"].as_str().unwrap(),
            "json",
            0,
        ))
        .unwrap();
        assert_eq!(review["selected"], 0);
        assert_eq!(review["withheld"]["ambiguous_name"], 2);
        entries[0].1["name"] = json!("First Firm");
        entries[1].0 = "CIK0000000457.json";
        fail(&zip(&entries));
        let mut duplicate = raw.clone();
        for i in 0..duplicate.len() - 18 {
            if &duplicate[i..i + 18] == b"CIK0000000456.json" {
                duplicate[i..i + 18].copy_from_slice(b"CIK0000000123.json");
            }
        }
        fail(&duplicate);
        assert!(proxy.try_recv().unwrap().is_none());
    }

    #[test]
    fn gleif_hierarchy_and_succession_preserve_independent_identity() {
        use std::collections::{BTreeMap, BTreeSet};
        let proxy = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let runner = Runner {
            binary: env!("CARGO_BIN_EXE_canon").into(),
            cwd: root.to_owned(),
            home: root.join("empty home"),
            bundle: root.to_owned(),
            proxy: Some(format!("http://{}", proxy.server_addr())),
        };
        fs::create_dir(&runner.home).unwrap();
        let digest = |bytes: &[u8]| format!("blake3:{}", blake3::hash(bytes));
        let make_lei = |index: u32| {
            let body = format!("123400{index:012}");
            let check = 98 - format!("{body}00").parse::<u128>().unwrap() % 97;
            format!("{body}{check:02}")
        };
        let ids: Vec<_> = (1..=11).map(make_lei).collect();
        let names = [
            "Child",
            "Direct",
            "Ultimate",
            "Former",
            "Successor",
            "Excluded",
            "Conflict",
            "Unreported",
            "Foreign",
            "Lapsed",
            "Missing parent",
        ];
        let mut entities: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                json!({
                    "lei":ids[i],"legal_name":name,"entity_status":"ACTIVE",
                    "registration_status":"ISSUED","jurisdiction":"US","recorded_at":"2026-02-01",
                    "valid_from":"2019-01-01"
                })
            })
            .collect();
        entities[0]["other_names"] = json!(["Trading alias", "Shared"]);
        entities[0]["former_names"] =
            json!([{"name":"Earlier name","from":"2011-01-01","to":"2018-01-01"}]);
        entities[1]["other_names"] = json!(["Shared"]);
        entities[1]["former_names"] = json!(["Shared"]);
        entities[5]["successor_name_1"] = json!("Unresolved successor");
        entities[3]["entity_status"] = json!("INACTIVE");
        entities[3]["registration_status"] = json!("RETIRED");
        entities[3]["successors"] =
            json!([{"lei":ids[4],"effective_date":"2025-04-01","recorded_at":"2025-05-01"}]);
        entities[8]["jurisdiction"] = json!("GB");
        entities[9]["registration_status"] = json!("LAPSED");
        let direct = "IS_DIRECTLY_CONSOLIDATED_BY";
        let ultimate = "IS_ULTIMATELY_CONSOLIDATED_BY";
        let edge = |child: usize, parent: usize, role: &str, start: &str| {
            json!({
                "start_node_id":ids[child],"end_node_id":ids[parent],"relationship_type":role,
                "relationship_status":"ACTIVE","valid_from":start,"valid_to":"2027-01-01","recorded_at":"2026-01-04"
            })
        };
        let mut level2 = vec![
            edge(0, 1, direct, "2024-01-01"),
            edge(0, 2, ultimate, "2022-01-01"),
            edge(5, 1, direct, "2020-01-01"),
            edge(6, 1, direct, "2020-01-01"),
            edge(6, 2, direct, "2020-01-01"),
            edge(7, 1, ultimate, ""),
            edge(10, 9, direct, "2020-01-01"),
        ];
        let exceptions = vec![
            json!({"lei":ids[5],"exception_category":"DIRECT_ACCOUNTING_CONSOLIDATION_PARENT",
            "exception_reason1":"NON_CONSOLIDATING"}),
            json!({"lei":ids[7],"exception_category":"DIRECT_ACCOUNTING_CONSOLIDATION_PARENT",
            "exception_reason1":"NO_KNOWN_PERSON"}),
        ];
        let policy =
            json!({"version":"canon.gleif.match_profile.v1","scope":"group","grain":"organisation",
            "as_of":"2026-03-01","jurisdictions":["US"]})
            .to_string();
        fs::write(root.join("profile.yaml"), &policy).unwrap();
        let local = |rows: &[Value], relations: &[Value], exc: &[Value]| {
            let mut files = BTreeMap::new();
            for (path, records) in [
                ("l1.json", rows),
                ("l2.json", relations),
                ("exceptions.json", exc),
            ] {
                let raw = serde_json::to_vec(records).unwrap();
                fs::write(root.join(path), &raw).unwrap();
                files.insert(path, digest(&raw));
            }
            let input = json!({"version":"canon.gleif.snapshot.v1","profile_blake3":digest(policy.as_bytes()),
                "scope":"group","as_of":"2026-03-01","origin_ids":["gleif"],"level1":["l1.json"],
                "level2":["l2.json"],"exceptions":["exceptions.json"],"files":files});
            fs::write(root.join("input.json"), input.to_string()).unwrap();
        };
        let filing = |i: usize| {
            json!({"obs_id":format!("f{i:02}"),"surface":format!("Filing {i}"),
            "keys":{"lei":ids[i]},"entity_type":"organisation","context":{"scope":"group"},"attrs":{"as_of":"2026-03-01"},
            "source":{"channel":"filing","id":"filings","ancestry":{"status":"known","origin_source_ids":["filing-source"]}}})
        };
        let mut filings: Vec<_> = (0..ids.len()).map(filing).collect();
        let mut missing = filing(0);
        missing["obs_id"] = json!("named");
        missing["surface"] = json!("Shared");
        missing["keys"] = json!({});
        filings.push(missing);
        let write = |path: &str, rows: &[Value]| {
            fs::write(
                root.join(path),
                rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
            )
            .unwrap()
        };
        write("filings.jsonl", &filings);
        let refresh = |db: &str, code| {
            let out = runner.command(
                &[
                    "registry",
                    "provider-index",
                    "--database",
                    db,
                    "--input-manifest",
                    "input.json",
                    "--profile",
                    "profile.yaml",
                ],
                code,
            );
            serde_json::from_slice::<Value>(&out).unwrap()
        };
        let search = |db: &str, snapshot: &str, mode: &str| {
            runner.command(
                &[
                    "registry",
                    "search-evidence",
                    "--source",
                    "gleif",
                    "--cache",
                    db,
                    "--provider-config",
                    &format!("snapshot={snapshot}"),
                    "--profile",
                    "profile.yaml",
                    "--observations",
                    "filings.jsonl",
                    "--emit",
                    mode,
                ],
                0,
            )
        };
        let report = |db: &str| {
            let info = refresh(db, 0);
            let pin = info["snapshot"].as_str().unwrap();
            let first = search(db, pin, "json");
            assert_eq!(first, search(db, pin, "json"));
            (info, serde_json::from_slice::<Value>(&first).unwrap())
        };
        local(&entities, &level2, &exceptions);
        let (snapshot, first) = report("base.sqlite");
        let admitted = first["evidence"].as_array().unwrap();
        assert_eq!(first["selected"], 8);
        assert_eq!(
            first["withheld"],
            json!({"ambiguous_name":1,"inactive_entity":1,"jurisdiction_mismatch":1,"registration_status":1,
            "reporting_exception":1,"conflicting_parents":2,"unsupported_relationship":1,"ungrounded_endpoint":1})
        );
        let roles: BTreeMap<_, _> = admitted
            .iter()
            .filter(|e| e["type"] == "related")
            .map(|e| (e["basis"]["relation"].as_str().unwrap(), e))
            .collect();
        assert_eq!(roles.len(), 3);
        let obs: BTreeMap<_, _> = first["observations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| (o["surface"].as_str().unwrap(), &o["obs_id"]))
            .collect();
        for (role, parent, begin) in [
            ("parent_of", "Direct", "2024-01-01T00:00:00Z"),
            ("ultimate_parent_of", "Ultimate", "2022-01-01T00:00:00Z"),
        ] {
            assert_eq!(&roles[role]["left"], obs[parent]);
            assert_eq!(&roles[role]["right"], obs["Child"]);
            assert_eq!(roles[role]["basis"]["valid_time"]["start_at"], begin);
            assert_eq!(roles[role]["basis"]["valid_time"]["end_bound"], "exclusive");
            assert_eq!(
                roles[role]["basis"]["provider_fact"]["parent_source"]["field_path"],
                "end_node_id"
            );
        }
        assert_eq!(&roles["successor_of"]["left"], obs["Successor"]);
        assert_eq!(roles["successor_of"]["right"], "f03");
        assert_eq!(
            roles["successor_of"]["basis"]["valid_time"]["start_at"],
            "2025-04-01T00:00:00Z"
        );
        let aliases = first["matches"][11]["alternatives"].as_array().unwrap();
        assert_eq!(aliases.len(), 3);
        assert_eq!(
            aliases
                .iter()
                .map(|a| a["lei"].as_str().unwrap())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from([ids[0].as_str(), ids[1].as_str()])
        );
        assert!(
            first["matches"][5]
                .to_string()
                .contains("NON_CONSOLIDATING")
        );
        assert!(first["matches"][0].to_string().contains("Earlier name"));
        let pin = snapshot["snapshot"].as_str().unwrap();
        for mode in ["observations", "evidence"] {
            fs::write(
                root.join(format!("{mode}.jsonl")),
                search("base.sqlite", pin, mode),
            )
            .unwrap();
        }
        fs::write(root.join("rules.yml"),"version: canon.entity.session.rules.v1\nkeys:\n  authoritative: [lei]\ntier_a:\n  evidence_types: [same_key, asserted_alias]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 2\n  min_distinct_lineages: 2\nstandalone:\n  mint_when_authoritative_key: true\n").unwrap();
        let run = |registry: &str, work: &str, relations: bool| {
            runner.command(
                &[
                    "session",
                    "init",
                    "--goal",
                    "Accounting consolidation",
                    "--registry",
                    registry,
                    "--registry-id",
                    "firms",
                    "--prefix",
                    "ORG",
                    "--zero-pad",
                    "3",
                    "--work-dir",
                    work,
                ],
                0,
            );
            for (verb, file) in [
                ("ingest", "filings.jsonl"),
                ("ingest", "observations.jsonl"),
                ("assert", "evidence.jsonl"),
            ] {
                runner.command(&["session", verb, work, file], 0);
            }
            let solved: Value = serde_json::from_slice(
                &runner.command(&["session", "solve", work, "--rules", "rules.yml"], 0),
            )
            .unwrap();
            assert_eq!(
                solved["summary"]["relations"],
                if relations { 3 } else { 0 }
            );
            let commit: Value = serde_json::from_slice(
                &runner.command(&["session", "commit", work, "--next-version", "0.1.0"], 0),
            )
            .unwrap();
            assert_eq!(commit["relations_written"], if relations { 3 } else { 0 });
            runner.command(
                &[
                    "session",
                    "export",
                    work,
                    "--format",
                    "evidence-closure",
                    "--out",
                    &format!("{work}-closure"),
                ],
                0,
            );
            let output = runner.command(
                &[
                    "tape.csv",
                    "--registry",
                    registry,
                    "--column",
                    "name",
                    "--explicit",
                    "--plain-json-values",
                    "--no-witness",
                ],
                1,
            );
            (
                serde_json::from_slice::<Value>(&output).unwrap(),
                commit["minted"].as_array().unwrap().len(),
            )
        };
        fs::write(root.join("tape.csv"),"name\nChild\nDirect\nUltimate\nFiling 3\nSuccessor\nTrading alias\nEarlier name\nShared\nFormer\n").unwrap();
        write("filings.jsonl", &filings[..11]);
        let (published, minted) = run("registry", "joint", true);
        let ids_by_name: BTreeMap<_, _> = published["mappings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["input"].as_str().unwrap(),
                    row["canonical_id"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(ids_by_name.len(), 5);
        assert_eq!(ids_by_name.values().collect::<BTreeSet<_>>().len(), 5);
        let facts = fs::read_to_string(root.join("registry/relations.jsonl")).unwrap();
        let facts: Vec<Value> = facts
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(facts.len(), 3);
        for fact in &facts {
            let (subject, object) = match fact["relation"]["value"].as_str().unwrap() {
                "parent_of" => ("Direct", "Child"),
                "ultimate_parent_of" => ("Ultimate", "Child"),
                "successor_of" => ("Successor", "Filing 3"),
                _ => panic!("unexpected role"),
            };
            assert_eq!(fact["subject"]["identity_id"], ids_by_name[subject]);
            assert_eq!(fact["object"]["identity_id"], ids_by_name[object]);
            assert_eq!(
                fact["valid_time"],
                roles[fact["relation"]["value"].as_str().unwrap()]["basis"]["valid_time"]
            );
        }
        write(
            "evidence.jsonl",
            &admitted
                .iter()
                .filter(|e| e["type"] == "same_key")
                .cloned()
                .collect::<Vec<_>>(),
        );
        let (control, control_minted) = run("control", "identities", false);
        assert_eq!(minted, control_minted);
        let keys = |registry: &str| {
            fs::write(root.join("keys.csv"), format!("lei\n{}\n", ids.join("\n"))).unwrap();
            let result: Value = serde_json::from_slice(&runner.command(
                &[
                    "keys.csv",
                    "--registry",
                    registry,
                    "--column",
                    "lei",
                    "--explicit",
                    "--plain-json-values",
                    "--no-witness",
                ],
                0,
            ))
            .unwrap();
            result["mappings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    (
                        row["input"].as_str().unwrap().to_owned(),
                        row["canonical_id"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        };
        let accepted = keys("registry");
        assert_eq!(accepted, keys("control"));
        assert_eq!(accepted[&ids[3]], ids_by_name["Filing 3"]);
        assert_eq!(accepted[&ids[4]], ids_by_name["Successor"]);
        assert_eq!(control["mappings"], published["mappings"]);
        assert_eq!(control["unresolved"], published["unresolved"]);
        write("filings.jsonl", &filings);
        let mut input: Value = serde_json::from_str(include_str!(
            "fixtures/providers/neutral-identity/portable/input.json"
        ))
        .unwrap();
        let mut portable: Value = serde_json::from_str(&policy).unwrap();
        portable["package_bindings"] = input["package_bindings"].clone();
        portable["projection"] =
            json!({"namespace":"lei","match_field":"lei","surface_field":"legal_name"});
        let profile = portable.to_string();
        input["profile_version"] = portable["version"].clone();
        input["profile_blake3"] = json!(digest(profile.as_bytes()));
        input["as_of"] = portable["as_of"].clone();
        input["scope"] = portable["scope"].clone();
        input["origin_ids"] = json!(["gleif"]);
        input["provider_manifest"]["provider_id"] = json!("pkg.gleif_offline");
        input["provider_manifest"]["mapping"]["fact_schema"] = json!("canon.gleif.fact.v1");
        let mut source = String::new();
        let mut records = Vec::new();
        for (role, items, field) in [
            ("entity", &entities, "lei"),
            ("relationship", &level2, "start_node_id"),
            ("exception", &exceptions, "lei"),
        ] {
            for item in items {
                let mut row = item.clone();
                row["source_role"] = json!(role);
                row["as_of"] = portable["as_of"].clone();
                row["identifier_namespace"] = json!("lei");
                row["veto"] = json!("false");
                source.push_str(&format!("{row}\n"));
                let mut fields = json!({"as_of":row["as_of"],"value":row[field],"identifier_namespace":"lei","veto":"false"});
                fields[field] = row[field].clone();
                if role == "entity" {
                    fields["legal_name"] = row["legal_name"].clone();
                }
                let ordinal = records.len() + 1;
                records.push(json!({"fact_key":format!("record-{ordinal}"),"fact_schema":"canon.gleif.fact.v1",
                    "fields":fields,"locator":{"source_path":"source.jsonl","line_number":ordinal,"record_ordinal":ordinal,"field_path":field}}));
            }
        }
        let source_pin = digest(source.as_bytes());
        let mut part = String::new();
        for row in &mut records {
            row["source_digest"] = json!(source_pin);
            part.push_str(&format!("{row}\n"));
        }
        input["source_manifest"]["files"][0]["bytes"] = json!(source.len());
        input["source_manifest"]["files"][0]["content_digest"] = json!(source_pin);
        input["parts"] = json!([{"path":"facts.jsonl","records":records.len(),"bytes":part.len(),"content_digest":digest(part.as_bytes())}]);
        for (name, bytes) in [
            ("input.json", input.to_string()),
            ("source.jsonl", source),
            ("facts.jsonl", part),
            ("profile.yaml", profile),
        ] {
            fs::write(root.join(name), bytes).unwrap();
        }
        let frozen = |provider: &str| {
            runner.command(
                &[
                    "registry",
                    "search-evidence",
                    "--source",
                    provider,
                    "--profile",
                    "profile.yaml",
                    "--input-manifest",
                    "input.json",
                    "--observations",
                    "filings.jsonl",
                ],
                0,
            )
        };
        let direct_bytes = frozen("gleif");
        assert_eq!(direct_bytes, frozen("frozen"));
        let portable: Value = serde_json::from_slice(&direct_bytes).unwrap();
        let (_, cached) = report("portable.sqlite");
        assert_eq!(portable["matches"], cached["matches"]);
        assert_eq!(portable["withheld"], first["withheld"]);
        assert_eq!(portable["selected"], first["selected"]);
        fs::write(root.join("profile.yaml"), &policy).unwrap();
        fs::create_dir(root.join("golden")).unwrap();
        let mut files = BTreeMap::new();
        let mut csv = csv::Writer::from_writer(Vec::new());
        csv.write_record([
            "LEI",
            "Entity.LegalName",
            "Entity.EntityStatus",
            "Registration.RegistrationStatus",
            "Entity.LegalJurisdiction",
            "Registration.LastUpdateDate",
        ])
        .unwrap();
        for (key, name) in ids.iter().zip(names).take(3) {
            csv.write_record([key.as_str(), name, "ACTIVE", "ISSUED", "US", "2026-01-01"])
                .unwrap();
        }
        let lei2 = csv.into_inner().unwrap();
        let rr = format!(
            "Relationship.StartNode.NodeID,Relationship.EndNode.NodeID,Relationship.RelationshipType,Relationship.RelationshipStatus,Relationship.RelationshipPeriods.RelationshipPeriod.1.periodType,Relationship.RelationshipPeriods.RelationshipPeriod.1.startDate,Relationship.RelationshipPeriods.RelationshipPeriod.2.periodType,Relationship.RelationshipPeriods.RelationshipPeriod.2.startDate,Relationship.RelationshipPeriods.RelationshipPeriod.2.endDate,Registration.LastUpdateDate\n{},{},{direct},ACTIVE,ACCOUNTING_PERIOD,2020-01-01,RELATIONSHIP_PERIOD,2024-01-01,2027-01-01,2026-01-01\n",
            ids[0], ids[1]
        );
        let re = format!(
            "LEI,ExceptionCategory,ExceptionReason.1\n{},ULTIMATE_ACCOUNTING_CONSOLIDATION_PARENT,NO_KNOWN_PERSON\n",
            ids[0]
        );
        for (name, raw) in [
            ("golden/lei2.csv", lei2.as_slice()),
            ("golden/rr.csv", rr.as_bytes()),
            ("golden/re.csv", re.as_bytes()),
        ] {
            fs::write(root.join(name), raw).unwrap();
            files.insert(name, digest(raw));
        }
        let golden = json!({"version":"canon.gleif.snapshot.v1","profile_blake3":digest(policy.as_bytes()),
            "scope":"group","as_of":"2026-03-01","origin_ids":["gleif"],"golden_copy_dir":"golden","files":files});
        fs::write(root.join("input.json"), golden.to_string()).unwrap();
        let (_, csv) = report("golden.sqlite");
        assert_eq!(csv["selected"], 3);
        assert_eq!(csv["evidence"].as_array().unwrap().len(), 4);
        assert!(csv["matches"][0].to_string().contains("NO_KNOWN_PERSON"));
        let relation = csv["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == "related")
            .unwrap();
        assert_eq!(relation["basis"]["relation"], "parent_of");
        assert_eq!(
            relation["basis"]["provider_fact"]["parent_source"]["field_path"],
            "Relationship.EndNode.NodeID"
        );
        assert_eq!(relation["source"]["raw_locator"]["line_number"], 2);
        assert_eq!(
            relation["basis"]["valid_time"]["start_at"],
            "2024-01-01T00:00:00Z"
        );
        assert_eq!(
            relation["basis"]["provider_fact"]["start_source"]["field_path"],
            "Relationship.RelationshipPeriods.RelationshipPeriod.2.startDate"
        );
        fs::write(root.join("golden/re.csv"), b"corrupt").unwrap();
        refresh("golden.sqlite", 2);
        let mut malformed = golden.clone();
        malformed["files"]["golden/re.csv"] = json!(digest(b"corrupt"));
        fs::write(root.join("input.json"), malformed.to_string()).unwrap();
        refresh("malformed.sqlite", 2);
        fs::write(root.join("profile.yaml"), policy.replace("US", "GB")).unwrap();
        let error = runner.command(
            &[
                "registry",
                "search-evidence",
                "--source",
                "gleif",
                "--profile",
                "profile.yaml",
                "--observations",
                "filings.jsonl",
                "--cache",
                "base.sqlite",
                "--provider-config",
                &format!("snapshot={pin}"),
            ],
            2,
        );
        let error: Value = serde_json::from_slice(&error).unwrap();
        assert_eq!(error["refusal"]["detail"]["reason"], "artifact_contract");
        assert!(!error.to_string().contains(&ids[0]));
        fs::write(root.join("profile.yaml"), &policy).unwrap();
        level2[0]["recorded_at"] = json!("2026-02-01");
        local(&entities, &level2, &exceptions);
        let (_, updated) = report("recorded.sqlite");
        let parent = updated["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["basis"]["relation"] == "parent_of")
            .unwrap();
        assert_eq!(
            parent["basis"]["valid_time"],
            roles["parent_of"]["basis"]["valid_time"]
        );
        assert_ne!(
            parent["basis"]["provider_fact"]["recorded_at"],
            roles["parent_of"]["basis"]["provider_fact"]["recorded_at"]
        );
        let mut invalid_actors = entities.clone();
        invalid_actors[3]["jurisdiction"] = json!("GB");
        invalid_actors[5]
            .as_object_mut()
            .unwrap()
            .remove("valid_from");
        invalid_actors[5]["valid_to"] = json!("2023-01-01");
        invalid_actors[7]["successor_lei_1"] = json!(ids[9]);
        invalid_actors[7]["event_1_effective_date"] = json!("2020-01-01");
        invalid_actors[7]["event_1_type"] = json!("CHANGE_LEGAL_NAME");
        let mut invalid_edges = level2.clone();
        invalid_edges[0]["registration_status"] = json!("LAPSED");
        invalid_edges[1]["start_node_id_type"] = json!("OTHER");
        local(&invalid_actors, &invalid_edges, &exceptions);
        let (_, invalid) = report("unsupported.sqlite");
        assert_eq!(invalid["matches"][5]["reason"], "vetoed");
        assert!(invalid["matches"][7].to_string().contains("missing_period"));
        assert!(
            invalid["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["type"] != "related")
        );
        invalid_actors[0]["operation"] = json!("delete");
        local(&invalid_actors, &level2, &exceptions);
        refresh("deleted.sqlite", 2);
        invalid_actors[0]
            .as_object_mut()
            .unwrap()
            .remove("operation");
        invalid_actors[0]["veto"] = json!(true);
        local(&invalid_actors, &level2, &exceptions);
        refresh("boolean-veto.sqlite", 2);
        let mut bounded = entities.clone();
        bounded[3]["successors"] = json!([{"lei":ids[4],"valid_from":"2025-04-01","valid_to":"2027-04-01","recorded_at":"2025-05-01"}]);
        local(&bounded, &level2, &exceptions);
        let (_, dated) = report("dated.sqlite");
        let successor = dated["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["basis"]["relation"] == "successor_of")
            .unwrap();
        assert_eq!(
            successor["basis"]["provider_fact"]["start_source"]["field_path"],
            "/successors/0/valid_from"
        );
        assert_eq!(
            successor["basis"]["provider_fact"]["end_source"]["field_path"],
            "/successors/0/valid_to"
        );
        bounded[3]["entity_status"] = json!("UNKNOWN");
        local(&bounded, &level2, &exceptions);
        let (_, unrecognized) = report("unknown.sqlite");
        assert!(
            unrecognized["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["basis"]["relation"] != "successor_of")
        );
        level2.push(edge(1, 0, direct, "2020-01-01"));
        local(&entities, &level2, &exceptions);
        let (_, cycle) = report("cycle.sqlite");
        assert_eq!(cycle["withheld"]["cycle"], 2);
        assert!(
            cycle["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["basis"]["relation"] != "parent_of")
        );
        let mut broken = entities.clone();
        broken[0]["lei"] = json!("bad");
        local(&broken, &level2, &exceptions);
        refresh("invalid.sqlite", 2);
        println!(
            "gleif entities={} filings={} selected={} withheld={} published={} relations={} failures=0",
            entities.len(),
            filings.len(),
            first["selected"],
            first["withheld"],
            minted,
            facts.len()
        );
        assert!(proxy.try_recv().unwrap().is_none());
    }

    // One installed binary processes every stream. The expected partitions are
    // declared by the filing, independently of the provider responses.
    fn mixed_publication(installed: &Runner) {
        use std::{
            collections::BTreeMap,
            time::{Duration, Instant},
        };
        let start = Instant::now();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let runner = Runner {
            binary: installed.binary.clone(),
            cwd: root.to_owned(),
            home: installed.home.clone(),
            bundle: installed.bundle.clone(),
            proxy: None,
        };
        let run = |args: &[&str], exit| -> Value {
            let bytes = runner.command(args, exit);
            serde_json::from_slice(&bytes).unwrap()
        };
        let write = |name: &str, data: &str| {
            fs::write(root.join(name), data).unwrap();
            format!("blake3:{}", blake3::hash(data.as_bytes()))
        };
        let rows = |values: &[Value]| values.iter().map(|v| format!("{v}\n")).collect::<String>();
        let lei = |i: u32| {
            let body = format!("123400{i:012}");
            let check = 98 - format!("{body}00").parse::<u128>().unwrap() % 97;
            format!("{body}{check:02}")
        };
        let day = "2026-03-01";
        let filing = |id: &str, name: &str, keys: Value| {
            json!({
                "obs_id":id,"entity_type":"organisation","surface":name,"keys":keys,
                "attrs":{"as_of":day},"context":{"scope":"group"},
                "source":{"channel":"filing","id":"filing","ancestry":{"status":"known","origin_source_ids":["filing:1"]}}
            })
        };
        let mut originals = vec![
            filing("issuer", "Issuer filing", json!({"lei":lei(1),"cik":"123"})),
            filing("fund", "Fund filing", json!({"lei":lei(2),"cik":"456"})),
            filing("parent", "Parent filing", json!({"lei":lei(3)})),
            filing("retired", "Prior filing", json!({"lei":lei(4)})),
            filing("unknown", "Unknown filing", json!({})),
        ];
        let expected = [
            ["Issuer filing", "Issuer Ltd", "Issuer Corporation"],
            ["Fund filing", "Trust Fund", "Trust Registrant"],
            ["Parent filing", "Group Parent", "Group Parent"],
            ["Prior filing", "Prior filing", "Prior filing"],
        ];
        let key = "BBG000B9XRY4";
        let note = |id: &str, issuer: &str| {
            json!({
                "obs_id":id,"entity_type":"instrument","surface":format!("{issuer}: CLASS A"),
                "source":{"channel":"filing","id":"fixture","lineage":"filing:1"},
                "attrs":{"issuer":issuer,"currency":"USD","subtype":"CLASS A","maturity":"2030-04-12"}
            })
        };
        let mut instrument = note("note", "Issuer Ltd");
        instrument["keys"] = json!({"figi":key,"isin":"US0378331005"});
        let notes = [instrument, note("partial", "Other Issuer")];
        write("notes.jsonl", &rows(&notes));
        write("seed.csv", "query\nIssuer Ltd\nOther Issuer\n");
        write(
            "figi.yml",
            "version: canon.openfigi.match_profile.v1\ndistinct_subtypes: [CLASS A, CLASS B]\n",
        );
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let endpoint = format!("base_url=http://{}/v3/search", server.server_addr());
        let worker = std::thread::spawn(move || {
            for issuer in ["Issuer Ltd", "Other Issuer"] {
                let mut req = server
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap()
                    .unwrap();
                let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
                assert_eq!(body["query"], issuer);
                let mut page = json!({"data":[{"figi":key,"name":issuer,"securityType":"CLASS A","marketSector":"Mtge","ticker":"TWIN 04/12/30","securityDescription":"CLASS A USD"}]});
                if issuer == "Other Issuer" {
                    page["next"] = json!("unread");
                }
                req.respond(tiny_http::Response::from_string(page.to_string()))
                    .unwrap();
            }
        });
        let capture = [
            "registry",
            "search",
            "--seed",
            "seed.csv",
            "--seed-column",
            "query",
            "--cache",
            "figi",
            "--provider-config",
            &endpoint,
            "--provider-config",
            "max_pages=1",
            "--rate-limit-ms",
            "1",
        ];
        let result = run(&capture, 0);
        worker.join().unwrap();
        assert_eq!(
            result["candidate_sets"][1]["status"],
            "incomplete_pagination"
        );
        assert_eq!(
            result,
            run(&[capture.as_slice(), &["--replay"]].concat(), 0)
        );
        let figi = run(
            &[
                "registry",
                "search-evidence",
                "--observations",
                "notes.jsonl",
                "--profile",
                "figi.yml",
                "--cache",
                "figi",
                "--provider-config",
                &endpoint,
                "--provider-config",
                "max_pages=1",
                "--emit",
                "json",
            ],
            0,
        );
        assert_eq!(figi["evidence"][0]["type"], "same_key");
        assert_eq!(figi["evidence"].as_array().unwrap().len(), 1);
        let mut level1:Vec<_> = ["Issuer Ltd","Trust Fund","Group Parent","Retired"].iter().enumerate().map(|(i,name)|json!({
            "lei":lei(i as u32+1),"legal_name":name,"entity_status":"ACTIVE","registration_status":"ISSUED"
        })).collect();
        level1[3]["entity_status"] = json!("INACTIVE");
        level1[3]["successors"] =
            json!([{"lei":lei(1),"effective_date":"2025-01-01","recorded_at":"2025-02-01"}]);
        let edges:Vec<_> = [1,2].map(|i|json!({"start_node_id":lei(i),"end_node_id":lei(3),"relationship_type":"IS_DIRECTLY_CONSOLIDATED_BY","relationship_status":"ACTIVE","valid_from":"2020-01-01"})).into();
        let local = |provider: &str,
                     schema: &str,
                     mut manifest: Value,
                     files: BTreeMap<&str, String>| {
            let profile = json!({"version":format!("canon.{schema}.match_profile.v1"),"grain":"organisation","scope":"group","as_of":day});
            manifest["profile_blake3"] =
                json!(write(&format!("{provider}.yml"), &profile.to_string()));
            manifest["version"] = json!(format!("canon.{schema}.snapshot.v1"));
            manifest["scope"] = json!("group");
            manifest["as_of"] = json!(day);
            manifest["origin_ids"] = json!([provider]);
            manifest["files"] = json!(files);
            write(&format!("{provider}.json"), &manifest.to_string());
        };
        let gleif = |entities: &[Value]| {
            local(
                "gleif",
                "gleif",
                json!({"level1":["l1.json"],"level2":["l2.json"],"exceptions":["exceptions.json"]}),
                BTreeMap::from([
                    ("l1.json", write("l1.json", &json!(entities).to_string())),
                    ("l2.json", write("l2.json", &json!(edges).to_string())),
                    ("exceptions.json", write("exceptions.json", "[]")),
                ]),
            )
        };
        gleif(&level1);
        fs::create_dir(root.join("sec")).unwrap();
        local("sec-edgar","sec_edgar",json!({"index_dir":"sec","submissions_dir":"sec","ciks":["123","456"]}),BTreeMap::from([
            ("sec/company_tickers_exchange.json",write("sec/company_tickers_exchange.json",&json!({"fields":["cik","name","ticker","exchange"],"data":[[123,"Issuer Corporation","A","NYSE"],[456,"Trust Registrant","B","NYSE"]]}).to_string())),
            ("sec/cik-lookup-data.txt",write("sec/cik-lookup-data.txt","Issuer Corporation:0000000123:\nTrust Registrant:0000000456:\n")),
            ("sec/CIK0000000123.json",write("sec/CIK0000000123.json",&json!({"cik":"123","name":"Issuer Corporation","formerNames":[{"name":"Former issuer","from":"2012-01-01","to":"2019-01-01"}]}).to_string())),
            ("sec/CIK0000000456.json",write("sec/CIK0000000456.json",&json!({"cik":"456","name":"Trust Registrant"}).to_string()))
        ]));
        write("filings.jsonl", &rows(&originals));
        let project = |source: &str| {
            let database = format!("{source}.sqlite");
            let profile = format!("{source}.yml");
            let info = run(
                &[
                    "registry",
                    "provider-index",
                    "--profile",
                    &profile,
                    "--input-manifest",
                    &format!("{source}.json"),
                    "--database",
                    &database,
                ],
                0,
            );
            let pin = format!("snapshot={}", info["snapshot"].as_str().unwrap());
            let args = [
                "registry",
                "search-evidence",
                "--source",
                source,
                "--profile",
                &profile,
                "--cache",
                &database,
                "--provider-config",
                &pin,
                "--observations",
                "filings.jsonl",
                "--emit",
                "json",
            ];
            let result = run(&args, 0);
            assert_eq!(result, run(&args, 0));
            result
        };
        let sec = project("sec-edgar");
        let first = project("gleif");
        let external: Value = serde_json::from_slice(&installed.search("json", 0)).unwrap();
        assert_eq!(external["selected"], 1);
        assert_eq!(external["withheld"]["ambiguous"], 1);
        originals.extend(
            fs::read_to_string(installed.bundle.join("filings.jsonl"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()),
        );
        assert_eq!(sec["selected"], 2);
        assert_eq!(first["selected"], 3);
        assert_eq!(first["withheld"]["inactive_entity"], 1);
        let mut kinds = serde_json::Map::new();
        for (grain, prefix) in [("instrument", "INS"), ("organisation", "ORG")] {
            kinds.insert(grain.into(),json!({"registry":grain,"registry_id":grain,"canonical_type":grain,"prefix":prefix,"zero_pad":4,"alias_file":"aliases.json","key_file":"keys.json"}));
        }
        write(
            "registries.json",
            &json!({"version":"canon.session.registries.v1","kinds":kinds}).to_string(),
        );
        write(
            "rules.yml",
            "version: canon.entity.session.rules.v1\nkeys:\n  authoritative: [cik, lei, figi, isin, id.synthetic.external]\ntier_a:\n  evidence_types: [same_key, asserted_alias]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 2\n  min_distinct_lineages: 2\nstandalone:\n  mint_when_authoritative_key: true\n",
        );
        write(
            "review.yml",
            "schema_version: canon.session.adjudications.v1\nasserted_by: human:reviewer\ndecisions:\n  - id: fund-is-separate\n    type: distinct\n    left: {observation_id: issuer}\n    right: {observation_id: fund}\n    rationale: Separate registrations in the filing.\n    citations: ['filing:1']\n",
        );
        let evidence = vec![
            json!({"type":"related","left":"note","right":"issuer","basis":{"relation":"issued_by","subject":"note"},"source":{"channel":"filing","id":"fixture","lineage":"filing:1"},"asserted_by":"agent:fixture"}),
        ];
        originals.extend(notes);
        write("originals.jsonl", &rows(&originals));
        let publish = |work: &str, gleif: &Value, version: &str| {
            let mut observations = Vec::new();
            let mut assertions = evidence.clone();
            for report in [gleif, &sec, &figi, &external] {
                observations.extend_from_slice(report["observations"].as_array().unwrap());
                assertions.extend_from_slice(report["evidence"].as_array().unwrap());
            }
            write("providers.jsonl", &rows(&observations));
            write("evidence.jsonl", &rows(&assertions));
            run(
                &[
                    "session",
                    "init",
                    "--goal",
                    "Mixed identity",
                    "--registries",
                    "registries.json",
                    "--work-dir",
                    work,
                ],
                0,
            );
            for (verb, file, count) in [
                ("ingest", "originals.jsonl", originals.len()),
                ("ingest", "providers.jsonl", observations.len()),
                ("assert", "evidence.jsonl", assertions.len()),
            ] {
                let receipt = run(&["session", verb, work, file], 0);
                assert_eq!(receipt["accepted"], count, "{receipt}");
                assert_eq!(receipt["rejected"], json!([]));
            }
            assert_eq!(
                run(
                    &["session", "assert", work, "--adjudications", "review.yml"],
                    0
                )["accepted"],
                1
            );
            let solved = run(&["session", "solve", work, "--rules", "rules.yml"], 0);
            assert_eq!(solved["summary"]["dangling_evidence"], 0);
            let committed = run(&["session", "commit", work, "--next-version", version], 0);
            for grain in ["instrument", "organisation"] {
                run(&["registry", "lint", grain], 0);
            }
            committed
        };
        let commit = publish("first", &first, "0.1.0");
        assert_eq!(commit["minted"].as_array().unwrap().len(), 6, "{commit}");
        assert_eq!(commit["relations_written"], 4);
        let exported = run(
            &[
                "session",
                "export",
                "first",
                "--format",
                "evidence-closure",
                "--out",
                "closures",
            ],
            0,
        );
        let closure = exported["closures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| root.join("closures").join(v["directory"].as_str().unwrap()))
            .map(|dir| fs::read_to_string(dir.join("observations.jsonl")).unwrap())
            .collect::<String>();
        for report in [&first, &sec, &figi, &external] {
            for observation in report["observations"].as_array().unwrap() {
                assert!(closure.contains(observation["obs_id"].as_str().unwrap()));
            }
        }
        let lookup = |grain: &str, names: &[&str]| {
            write("tape.csv", &format!("name\n{}\n", names.join("\n")));
            let args = [
                "tape.csv",
                "--registry",
                grain,
                "--column",
                "name",
                "--explicit",
                "--plain-json-values",
                "--no-witness",
            ];
            let bytes = runner.command(&args, 1);
            assert_eq!(bytes, runner.command(&args, 1));
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let orgs = lookup(
            "organisation",
            &[
                "Issuer filing",
                "Issuer Ltd",
                "Issuer Corporation",
                "Fund filing",
                "Trust Fund",
                "Trust Registrant",
                "Group Parent",
                "Parent filing",
                "Prior filing",
                "Former issuer",
                "Unknown filing",
                "Retired",
                "Alfa Research Collective",
                "Alpha Research Collective",
                "Beta Analysis Bureau",
            ],
        );
        let ids: BTreeMap<_, _> = orgs["mappings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["input"].as_str().unwrap(),
                    row["canonical_id"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(ids.len(), 11);
        assert_eq!(
            ids["Alfa Research Collective"],
            ids["Alpha Research Collective"]
        );
        for group in expected {
            assert!(group.iter().all(|name| ids[name] == ids[group[0]]));
        }
        assert_eq!(
            ids.values()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            5
        );
        let ins = lookup(
            "instrument",
            &["Issuer Ltd: CLASS A", "Other Issuer: CLASS A"],
        );
        assert_eq!(ins["summary"]["resolved"], 1);
        for grain in ["organisation", "instrument"] {
            run(
                &[
                    "registry",
                    "export",
                    "--format",
                    "key-crosswalk",
                    "--registry",
                    grain,
                    "--out",
                    &format!("{grain}.csv"),
                ],
                0,
            );
        }
        let crosswalk = fs::read_to_string(root.join("organisation.csv")).unwrap();
        assert!(
            crosswalk
                .lines()
                .any(|line| line.contains(&lei(1)) && line.contains("123"))
        );
        let security = fs::read_to_string(root.join("instrument.csv")).unwrap();
        assert!(security.contains(key) && security.contains("US0378331005"));
        level1[0]["legal_name"] = json!("Issuer Renamed");
        gleif(&level1);
        let corrected = project("gleif");
        let next = publish("second", &corrected, "0.1.1");
        assert_eq!(next["minted"], json!([]), "{next}");
        let reread = lookup(
            "organisation",
            &[
                "Issuer filing",
                "Issuer Renamed",
                "Trust Fund",
                "Unknown filing",
            ],
        );
        assert_eq!(reread["summary"]["resolved"], 3);
        assert!(
            reread["mappings"].as_array().unwrap().iter().any(
                |v| v["input"] == "Issuer Renamed" && v["canonical_id"] == ids["Issuer filing"]
            )
        );
        let veto = root.join("organisation/_escrow/cannot_link.jsonl");
        let before = fs::read_to_string(&veto).unwrap();
        let constraint: Value = serde_json::from_str(&before).unwrap();
        assert_eq!(constraint["left_key"], "cik:123");
        assert_eq!(constraint["right_key"], "cik:456");
        assert_eq!(constraint["reason"], "distinct");
        let correction = json!({"op":"supersede","superseded":ids["Prior filing"],"successor":ids["Issuer filing"],"succession":"merged_into","effective_date":"2025-01-01","inputs":["Successor notice"],"reviewer":"human:reviewer","evidence_ids":["filing:1"],"reason":"Reviewed successor in the filing","source":{"channel":"filing","id":"filing:1"}});
        write("correction.jsonl", &rows(&[correction]));
        let fix = [
            "registry",
            "correct",
            "--registry",
            "organisation",
            "--from",
            "correction.jsonl",
            "--next-version",
            "0.1.2",
        ];
        assert_eq!(run(&fix, 0)["outcome"], "applied");
        assert_eq!(run(&fix, 0)["outcome"], "already_applied");
        let constraints = fs::read_to_string(veto).unwrap();
        assert!(constraints.starts_with(&before));
        let added: Value = serde_json::from_str(&constraints[before.len()..]).unwrap();
        assert_eq!(added["reason"], "superseded");
        let merge = json!({
            "op":"merge","survivor":ids["Issuer filing"],"retired":ids["Fund filing"],
            "reviewer":"human:reviewer","evidence_ids":["filing:1"],"reason":"Proposed common identity",
            "source":{"solve_hash":"blake3:solve","cluster_id":"cluster:issuer"}
        });
        write("merge.jsonl", &rows(&[merge]));
        let refused = run(
            &[
                "registry",
                "correct",
                "--registry",
                "organisation",
                "--from",
                "merge.jsonl",
                "--next-version",
                "0.1.3",
            ],
            2,
        );
        assert!(refused.to_string().contains("cannot-link"), "{refused}");
        assert_eq!(
            fs::read_to_string(root.join("organisation/_escrow/cannot_link.jsonl")).unwrap(),
            constraints
        );
        run(&["registry", "lint", "organisation"], 0);
        let readback = lookup(
            "organisation",
            &[
                "Prior filing",
                "Successor notice",
                "Trust Fund",
                "Unknown filing",
            ],
        );
        let mapped = readback["mappings"].as_array().unwrap();
        let old = mapped
            .iter()
            .find(|v| v["input"] == "Prior filing")
            .unwrap();
        assert_eq!(old["canonical_id"], ids["Prior filing"]);
        assert_eq!(old["succession"]["superseded_by"], ids["Issuer filing"]);
        assert!(
            mapped
                .iter()
                .any(|v| v["input"] == "Successor notice"
                    && v["canonical_id"] == ids["Issuer filing"])
        );
        assert!(
            mapped
                .iter()
                .any(|v| v["input"] == "Trust Fund" && v["canonical_id"] == ids["Fund filing"])
        );
        println!(
            "mixed replay: 9 filings, 6 minted, 4 relations, 3 unresolved, 0 duplicate mints, elapsed_ms={}",
            start.elapsed().as_millis()
        );
    }

    #[test]
    #[ignore = "requires pinned Twinning MCP and the separately built importer"]
    fn provider_twins_mcp_import_and_offline_replay() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
        let template = repo.join("tests/fixtures/providers/neutral-identity/portable");
        let importer = repo.join("examples/provider_import/target/debug/canon-provider-import");
        let binary = PathBuf::from(env!("CARGO_BIN_EXE_canon"));
        let query_id = "01234567-89ab-cdef-0123-456789abcdef";
        let columns = [
            "record_id",
            "record_kind",
            "cohort",
            "entity_key",
            "primary_name",
            "identifier_namespace",
            "identifier_value",
            "as_of",
            "veto",
        ];
        let rows: Vec<Value> = fs::read_to_string(template.join("source.jsonl"))
            .unwrap()
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                Value::Array(columns.iter().map(|column| row[*column].clone()).collect())
            })
            .collect();
        let request = json!({"endpoint":"ENDPOINT/mcp","query_id":query_id,"handle":"sample","revision":"wire-r1","origin":"source:1",
            "scope":"subset-a","as_of":"2026-03-01","columns":columns,"page_size":2,"max_rows":3,"max_calls":5,"max_bytes":65536});
        let tool = "edgar_data.fetch_result";
        let stub = |offset: usize, end: usize| {
            json!({
                "id":format!("page-{offset}"),"tool":tool,
                "arguments_equals":{"result_handle":"sample","offset":offset,"limit":if offset==0 {2}else{1}},
                "content":[{"type":"text","text":"synthetic"}],
                "_meta":{"cmdrvl.com/admissibility":{"sources":[{"ref":format!("snowflake:query_id={query_id}")}]}},
                "structuredContent":{"admissibility":{"standard_version":"1.0"},"result":{
                    "ok":true,"columns":columns,"rows":rows[offset..end],"row_count":end-offset,"complete":end==3,
                    "page":{"offset":offset,"total_rows":3,"next_offset":if end==3{Value::Null}else{json!(end)}}}}
            })
        };
        let manifest = json!({"protocolVersion":"2025-06-18","serverInfo":{"name":"synthetic","version":"1"},"capabilities":{"tools":{}},
            "tools":[{"name":tool,"outputSchema":{"type":"object"},"inputSchema":{"type":"object","properties":{"result_handle":{"type":"string"},"limit":{"type":"integer"},"offset":{"type":"integer"}},"required":["result_handle","limit","offset"],"additionalProperties":false}}],
            "response_stubs":[stub(0,2),stub(2,3)]});
        let replay = || {
            Command::new(&importer)
                .env_clear()
                .current_dir(root)
                .args([
                    "--canon",
                    binary.to_str().unwrap(),
                    "--output",
                    "cut",
                    "--replay",
                ])
                .output()
                .unwrap()
        };
        for (case, calls) in [
            ("complete", 5),
            ("denial", 5),
            ("drift", 5),
            ("duplicate", 5),
            ("truncated", 5),
            ("foreign", 5),
            ("revision", 5),
            ("missing", 5),
            ("calls", 4),
            ("rows", 4),
            ("bytes", 4),
            ("unsupported", 3),
        ] {
            let dir = root.join(case);
            fs::create_dir(&dir).unwrap();
            let mut spec = manifest.clone();
            let mut plan = request.clone();
            let final_page = &mut spec["response_stubs"][1];
            match case {
                "denial" => final_page["isError"] = json!(true),
                "drift" => {
                    final_page["structuredContent"]["result"]["columns"][0] = json!("unexpected")
                }
                "duplicate" => {
                    final_page["structuredContent"]["result"]["rows"][0] = rows[0].clone()
                }
                "truncated" => final_page["structuredContent"]["result"]["truncated"] = json!(true),
                "revision" => {
                    final_page["structuredContent"]["result"]["revision"] = json!("wire-r2")
                }
                "foreign" => {
                    final_page["_meta"]["cmdrvl.com/admissibility"]["sources"][0]["ref"] =
                        json!("snowflake:query_id=other")
                }
                "missing" => {
                    spec["response_stubs"].as_array_mut().unwrap().pop();
                }
                "rows" => plan["max_rows"] = json!(2),
                "calls" => plan["max_calls"] = json!(4),
                "bytes" => plan["max_bytes"] = json!(1200),
                "unsupported" => {
                    spec["tools"][0]["inputSchema"]["properties"]["offset"]["type"] =
                        json!("string")
                }
                _ => {}
            }
            fs::write(dir.join("plan.json"), plan.to_string()).unwrap();
            let prefix = format!(
                r#""{}" --canon "{}" --template "{}" --output cut"#,
                importer.display(),
                binary.display(),
                template.display()
            );
            let expected = if case == "complete" { 0 } else { 2 };
            let child = format!(
                r#"sed "s|ENDPOINT|$MCP_BASE_URL|" plan.json > request.json &&
                {prefix} --acquire 2> absent; test $? -eq 2 &&
                "{}" registry providers --emit json > providers.json &&
                {prefix} --request request.json > preview.json &&
                {prefix} --request request.json --acquire > result.json 2> log; test $? -eq {expected}"#,
                binary.display()
            );
            let report = super::twins::mcp(&dir, &spec, &child);
            let session = &report["session"];
            assert_eq!(session["request_count"], calls, "{case} {session}");
            assert_eq!(session["argument_refusals"], 0);
            assert_eq!(session["method_counts"]["initialize"], 1);
            assert_eq!(session["method_counts"]["tools/list"], 1);
            assert_eq!(
                session["method_counts"]["tools/call"].as_u64().unwrap_or(0),
                calls - 3
            );
            assert!(
                !fs::read_to_string(dir.join("log"))
                    .unwrap()
                    .contains("sample")
            );
            if case == "complete" {
                assert_eq!(session["response_stubs"], json!({"page-0":1,"page-2":1}));
                assert_eq!(session["refusal_count"], 0);
                fs::rename(dir.join("cut"), root.join("cut")).unwrap();
            } else {
                assert!(!dir.join("cut").exists(), "{case}");
            }
            let offline = replay();
            assert!(
                offline.status.success(),
                "{}",
                String::from_utf8_lossy(&offline.stderr)
            );
            let result: Value = serde_json::from_slice(&offline.stdout).unwrap();
            assert_eq!(result["calls"], 0);
            assert_eq!(result["selected"], 1);
        }
        let receipt_path = root.join("cut/receipt.json");
        let mut receipt: Value = serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
        assert_eq!(receipt["rows"], 3);
        assert_eq!(receipt["calls"], 5);
        let mut expected: Value =
            serde_json::from_slice(&fs::read(template.join("expected.json")).unwrap()).unwrap();
        let local = Runner {
            binary: binary.clone(),
            cwd: root.join("local"),
            home: root.into(),
            bundle: template,
            proxy: None,
        };
        let remote = Runner {
            binary: binary.clone(),
            cwd: root.join("remote"),
            home: root.into(),
            bundle: root.join("cut"),
            proxy: None,
        };
        for dir in [&local.cwd, &remote.cwd] {
            fs::create_dir(dir).unwrap();
        }
        let (_, _, lookup) = local.replay(&expected);
        expected["locator"]["source_path"] = json!("page-1.jsonl");
        let (_, _, imported_lookup) = remote.replay(&expected);
        assert_eq!(imported_lookup, lookup);
        receipt["pages"][0]["response_sha256"] = json!("tampered");
        fs::write(receipt_path, receipt.to_string()).unwrap();
        assert_eq!(replay().status.code(), Some(2));
        println!(
            "MCP: 5 calls, 2 matched pages, 3 rows, 1 published identity, 0 replay calls, {} bytes",
            receipt["bytes"]
        );
    }

    #[test]
    fn external_binary_frozen_intake() {
        let selection = (
            env::var_os("CANON_CONFORMANCE_BIN"),
            env::var_os("CANON_CONFORMANCE_FIXTURES"),
        );
        let (binary, root) = match selection {
            (Some(binary), Some(root)) => (PathBuf::from(binary), PathBuf::from(root)),
            (None, None) => (
                PathBuf::from(env!("CARGO_BIN_EXE_canon")),
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/providers/neutral-identity/portable"),
            ),
            _ => panic!("set both external conformance paths"),
        };
        assert!(binary.is_absolute() && root.is_absolute());
        let bin_hash = digest(&fs::read(&binary).unwrap());
        if let Some(pin) = env::var_os("CANON_CONFORMANCE_BIN_SHA256") {
            assert_eq!(bin_hash, pin.to_str().unwrap(), "binary pin mismatch");
        } else if binary != Path::new(env!("CARGO_BIN_EXE_canon")) {
            assert_eq!(
                bin_hash,
                digest(&fs::read(env!("CARGO_BIN_EXE_canon")).unwrap()),
                "binary pin mismatch"
            );
        }
        let inventory = fs::read(root.join("inventory.json")).unwrap();
        assert_eq!(inventory, INVENTORY, "fixture inventory mismatch");
        let pins: Value = serde_json::from_slice(&inventory).unwrap();
        assert_eq!(pins["version"], "neutral_fixture_inventory.v1");
        let files = pins["sha256"].as_object().unwrap();
        for (name, hash) in files {
            assert_eq!(
                digest(&fs::read(root.join(name)).unwrap()),
                *hash,
                "fixture mismatch {name}"
            );
        }
        let expected: Value =
            serde_json::from_slice(&fs::read(root.join("expected.json")).unwrap()).unwrap();
        let input: Value =
            serde_json::from_slice(&fs::read(root.join("input.json")).unwrap()).unwrap();
        assert_eq!(input["version"], expected["input"]);
        assert_eq!(input["profile_version"], expected["profile"]);
        let tmp = tempfile::tempdir().unwrap();
        let stage = |label: &str| {
            let base = tmp.path().join(label);
            let runner = Runner {
                binary: binary.clone(),
                cwd: base.join("unrelated"),
                home: base.join("empty home"),
                bundle: base.join("bundle"),
                proxy: None,
            };
            for folder in [&runner.home, &runner.cwd, &runner.bundle] {
                fs::create_dir_all(folder).unwrap();
            }
            for name in files.keys() {
                fs::copy(root.join(name), runner.bundle.join(name)).unwrap();
            }
            runner
        };
        let original = stage("original");
        let version = String::from_utf8(original.command(&["--version"], 0)).unwrap();
        assert_eq!(
            version.trim(),
            format!("canon {}", expected["cli_version"].as_str().unwrap())
        );
        println!(
            "external_binary_frozen_intake version={} revision={} target={} binary_sha256={bin_hash} inventory_sha256={} input={} report={} profile={}",
            version.trim(),
            env::var("CANON_CONFORMANCE_REVISION").unwrap_or_else(|_| "local".into()),
            env::var("CANON_CONFORMANCE_TARGET").unwrap_or_else(|_| format!(
                "{}-{}",
                env::consts::ARCH,
                env::consts::OS
            )),
            digest(&inventory),
            expected["input"],
            expected["report"],
            expected["profile"]
        );
        mixed_publication(&original);
        let first = original.replay(&expected);
        let moved = stage("relocated with spaces");
        fs::rename(&original.bundle, tmp.path().join("offline")).unwrap();
        assert_eq!(first, moved.replay(&expected));
        let other = stage("second producer");
        let mut changed = input.clone();
        changed["provider_manifest"]["provider_id"] = json!("pkg.independent.directory");
        changed["source_manifest"]["source_id"] = json!("independent_directory");
        fs::write(other.bundle.join("input.json"), changed.to_string()).unwrap();
        let second = other.replay(&expected);
        assert_eq!(first.0["matches"], second.0["matches"]);
        assert_eq!(
            second.0["observations"][0]["source"]["producer"],
            "pkg.independent.directory"
        );
        assert_eq!(first.2, second.2);
        for (case, name, from, to) in [
            ("part", "facts.jsonl", "alpha-001", "alpha-999"),
            ("profile", "profile.yaml", "neutral.v1", "neutral.v2"),
            (
                "unknown_field",
                "input.json",
                "\"complete\": true",
                "\"extra\": true, \"complete\": true",
            ),
        ] {
            let bad = stage(case);
            let path = bad.bundle.join(name);
            let bytes = fs::read_to_string(&path).unwrap();
            assert!(bytes.contains(from));
            fs::write(path, bytes.replace(from, to)).unwrap();
            bad.refuse(&expected, case);
        }
        #[cfg(unix)]
        {
            let bad = stage("escaping link");
            let path = bad.bundle.join("facts.jsonl");
            let outside = bad.cwd.join("facts.jsonl");
            fs::rename(&path, &outside).unwrap();
            std::os::unix::fs::symlink(outside, path).unwrap();
            bad.refuse(&expected, "escaping_link");
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct NeutralFixtureManifest {
    fixture_manifest_version: String,
    provider_manifest: ProviderManifest,
    source_path: String,
    source_media_type: String,
    source_manifest_version: String,
    source_id: String,
    source_version: String,
    source_revision: String,
    selection_predicate: String,
    package_bindings: NeutralPackageBindings,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct NeutralPackageBindings {
    ontology_package: String,
    identity_vocabulary_package: String,
    relationship_vocabulary_package: String,
    status_vocabulary_package: String,
    exception_vocabulary_package: String,
    identifier_namespace_package: String,
}

#[derive(Debug, Clone, Deserialize)]
struct NeutralExpectedFacts {
    selection_predicate: String,
    required_fact_families: Vec<String>,
    excluded_record_ids: Vec<String>,
    projected_facts: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct NeutralSourceRow {
    record_id: String,
    record_kind: String,
    cohort: String,
    entity_key: Option<String>,
    primary_name: Option<String>,
    alias_name: Option<String>,
    alias_kind: Option<String>,
    former_name: Option<String>,
    identifier_namespace: Option<String>,
    identifier_value: Option<String>,
    status: Option<String>,
    as_of: String,
    valid_from: Option<String>,
    valid_to: Option<String>,
    subject_entity_key: Option<String>,
    relation_type: Option<String>,
    object_entity_key: Option<String>,
    exception_code: Option<String>,
    exception_detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderMode {
    Valid,
    MissingProvenance,
    IncompatibleBindings,
    HiddenNetwork,
}

struct NeutralIdentityProvider {
    mode: ProviderMode,
}

struct EmissionContext<'a> {
    fact_schema: &'a str,
    source_path: &'a str,
    source_digest: &'a str,
    selection_predicate: &'a str,
    bindings: &'a NeutralPackageBindings,
}

struct FactSpec<'a> {
    fact_key: String,
    assertion_kind: &'a str,
    fact_family: &'a str,
    entity_key: Option<&'a str>,
    value: &'a str,
    vocabulary_package: &'a str,
    namespace_package: Option<&'a str>,
    field_path: &'a str,
}

#[test]
fn provider_sdk_docs_and_schema_describe_neutral_fact_family_boundary() {
    let schema: Value = serde_json::from_str(SCHEMA_JSON).expect("schema parses");
    let fixture = fixture_manifest();
    let lower_doc = PROVIDER_SDK_DOC.to_ascii_lowercase();

    assert_eq!(schema["title"], provider_manifest_schema_version());
    assert_eq!(schema["x-canon-contract"]["offline_build_only"], true);
    assert_eq!(
        schema["x-canon-contract"]["typed_fact_provenance_required"],
        true
    );
    assert_eq!(
        fixture.fixture_manifest_version,
        "neutral_provider_fixture.v1"
    );
    assert_eq!(
        fixture.provider_manifest.mapping.fact_schema,
        "canon.provider.neutral_identity_fact.v1"
    );

    for required in [
        "identity facts",
        "relationship facts",
        "status facts",
        "exception facts",
        "subset predicate",
        "compatibility policy",
        "invented neutral fixture records",
    ] {
        assert!(
            lower_doc.contains(required),
            "provider sdk docs should mention {required}"
        );
    }
}

#[test]
fn frozen_reader_verifies_shards_locators_and_resume_against_neutral_facts() {
    use canon::provider_sdk::ProviderSdkErrorCode as Code;
    use canon::registry::frozen::{self, Input, Outcome, Part};
    let fixture = fixture_manifest();
    let source = fixture_bundle(FIXTURE_SOURCE_JSONL, &fixture.source_revision);
    let expected = run_provider_conformance(
        &NeutralIdentityProvider {
            mode: ProviderMode::Valid,
        },
        &source,
        None,
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let manifest = root.join("input.json");
    let profile = root.join("profile.yaml");
    let profile_bytes = serde_json::to_vec(&serde_json::json!({
        "version":"neutral.v1","scope":"subset-a","grain":"organisation","as_of":"2026-03-01",
        "package_bindings":fixture.package_bindings
    }))
    .unwrap();
    std::fs::write(&profile, &profile_bytes).unwrap();
    std::fs::write(root.join(&fixture.source_path), FIXTURE_SOURCE_JSONL).unwrap();
    let mut input: Input = serde_json::from_value(serde_json::json!({
        "version":frozen::INPUT_VERSION,"provider_manifest":fixture.provider_manifest,
        "source_manifest":source.manifest,"scope":"subset-a","grain":"organisation","as_of":"2026-03-01",
        "complete":true,"origin_ids":["fixture:neutral"],"profile_version":"neutral.v1",
        "profile_blake3":format!("blake3:{}",blake3::hash(&profile_bytes)),
        "package_bindings":fixture.package_bindings,"parts":[],
        "pages":[{"source_path":fixture.source_path,"request_sha256":canon::distribution::cache::sha256_digest(b"subset-a"),
            "response_sha256":canon::distribution::cache::sha256_digest(FIXTURE_SOURCE_JSONL.as_bytes())}]
    })).unwrap();
    let part = |name: &str, records: &[ProviderFactRecord]| {
        let data = records
            .iter()
            .map(|fact| serde_json::to_string(fact).unwrap() + "\n")
            .collect::<String>();
        std::fs::write(root.join(name), &data).unwrap();
        Part {
            path: name.into(),
            content_digest: source_digest(&data),
            bytes: data.len(),
            records: records.len(),
        }
    };
    let write =
        |input: &Input| std::fs::write(&manifest, serde_json::to_vec(input).unwrap()).unwrap();
    let read = |checkpoint| frozen::read(&manifest, &profile, checkpoint, None);
    for chunk in [1, expected.facts.len()] {
        input.parts = expected
            .facts
            .chunks(chunk)
            .enumerate()
            .map(|(i, rows)| part(&format!("facts-{i}.jsonl"), rows))
            .collect();
        write(&input);
        let Outcome::Complete(result) = read(None).unwrap() else {
            panic!("expected a complete package")
        };
        assert_eq!(
            serde_json::to_value(&result.package).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
        assert_eq!(result.records, expected.facts.len());
        assert!(result.peak_buffered_records <= input.provider_manifest.limits.max_facts);
        println!(
            "records={} bytes={} rejected={} digest={}",
            result.records,
            result.bytes,
            result.package.quarantined_rows.len(),
            result.package.content_digest
        );
    }
    input.parts = vec![
        part("a.jsonl", &expected.facts[..1]),
        part("b.jsonl", &expected.facts[1..]),
    ];
    write(&input);
    let Outcome::Interrupted(checkpoint) =
        frozen::read(&manifest, &profile, None, Some(1)).unwrap()
    else {
        panic!("missing checkpoint")
    };
    let Outcome::Complete(resumed) = read(Some(&checkpoint)).unwrap() else {
        panic!("expected complete resume")
    };
    assert_eq!(resumed.package.content_digest, expected.content_digest);
    let mut changed = input.clone();
    changed.source_manifest.source_revision = "different".into();
    write(&changed);
    assert_eq!(
        read(Some(&checkpoint)).unwrap_err().code,
        Code::CheckpointConflict
    );
    let reject = |candidate: &Input, code: Code| {
        write(candidate);
        assert_eq!(read(None).unwrap_err().code, code);
    };
    for field in [
        "ontology_package",
        "identity_vocabulary_package",
        "relationship_vocabulary_package",
        "status_vocabulary_package",
        "exception_vocabulary_package",
        "identifier_namespace_package",
    ] {
        let mut value = serde_json::to_value(&input).unwrap();
        value["package_bindings"][field] = serde_json::json!("other");
        reject(
            &serde_json::from_value(value).unwrap(),
            Code::CompatibilityPolicy,
        );
    }
    let mut bad = input.clone();
    bad.parts[0].content_digest = "blake3:short".into();
    reject(&bad, Code::ArtifactContract);
    bad = input.clone();
    bad.parts[0].path = "absent".into();
    reject(&bad, Code::MissingSourceFile);
    bad.parts[0].path = "../outside".into();
    reject(&bad, Code::ArtifactContract);
    bad = input.clone();
    bad.attempted_network_access = true;
    reject(&bad, Code::OfflinePolicy);
    bad = input.clone();
    bad.used_source_paths.push("unknown".into());
    reject(&bad, Code::UndeclaredFile);
    bad = input.clone();
    bad.provider_manifest.limits.max_input_bytes = bad.parts[0].bytes;
    reject(&bad, Code::ResourceLimitExceeded);
    bad = input.clone();
    bad.parts[1] = part("duplicate.jsonl", &expected.facts[..1]);
    bad.provider_manifest.policies.duplicate_fact_policy =
        canon::provider_sdk::DuplicateFactPolicy::RejectBuild;
    reject(&bad, Code::DuplicateFact);
    bad.provider_manifest.policies.duplicate_fact_policy =
        canon::provider_sdk::DuplicateFactPolicy::QuarantineLaterDuplicates;
    write(&bad);
    let Outcome::Interrupted(duplicate_checkpoint) =
        frozen::read(&manifest, &profile, None, Some(1)).unwrap()
    else {
        panic!("missing checkpoint")
    };
    let Outcome::Complete(duplicate) = read(Some(&duplicate_checkpoint)).unwrap() else {
        panic!("missing result")
    };
    assert_eq!(duplicate.package.facts.len(), 1);
    assert_eq!(duplicate.package.quarantined_rows.len(), 1);
    let Outcome::Complete(uninterrupted) = read(None).unwrap() else {
        panic!("missing result")
    };
    assert_eq!(duplicate.package, uninterrupted.package);
    assert_eq!(
        duplicate.package.quarantined_rows[0].reason_code,
        "duplicate_fact_key"
    );
    let mut wrong = expected.facts[0].clone();
    wrong.locator.field_path = Some("record_kind".into());
    bad = input.clone();
    bad.parts[0] = part("wrong.jsonl", &[wrong]);
    reject(&bad, Code::DigestMismatch);
    // A real source file with a valid digest is still the wrong citation
    // when its record identity differs from the fact's original record.
    let other = FIXTURE_SOURCE_JSONL.replace("row-005", "row-999");
    std::fs::write(root.join("other.jsonl"), &other).unwrap();
    let mut source_file = input.source_manifest.files[0].clone();
    source_file.path = "other.jsonl".into();
    source_file.content_digest = source_digest(&other);
    source_file.bytes = other.len();
    let mut forged = expected.facts[0].clone();
    forged.locator.source_path = source_file.path.clone();
    forged.source_digest = source_file.content_digest.clone();
    bad = input.clone();
    bad.source_manifest.files.push(source_file);
    bad.parts[0] = part("forged.jsonl", &[forged]);
    reject(&bad, Code::DigestMismatch);
    bad = input.clone();
    bad.version = "canon.provider.input.v2".into();
    reject(&bad, Code::ArtifactContract);
    bad = input.clone();
    bad.profile_version = "neutral.v2".into();
    reject(&bad, Code::CompatibilityPolicy);
    bad = input.clone();
    bad.parts[0].bytes = usize::MAX;
    reject(&bad, Code::ResourceLimitExceeded);
    let mut forged_checkpoint = checkpoint.clone();
    forged_checkpoint.records = 0;
    write(&input);
    assert_eq!(
        read(Some(&forged_checkpoint)).unwrap_err().code,
        Code::CheckpointConflict
    );
    bad = input.clone();
    let mut wrong = expected.facts[0].clone();
    wrong.locator.record_ordinal = 500;
    bad.parts[0] = part("ordinal.jsonl", &[wrong]);
    reject(&bad, Code::ArtifactContract);
    bad = input.clone();
    bad.parts[0].records += 1;
    reject(&bad, Code::ArtifactContract);
    bad = input.clone();
    bad.pages[0].response_sha256 =
        canon::distribution::cache::sha256_digest(b"substituted response");
    reject(&bad, Code::DigestMismatch);
    bad = input.clone();
    bad.provider_manifest.limits.max_rows = 1;
    reject(&bad, Code::ResourceLimitExceeded);
    bad = input.clone();
    let malformed = "malformed\n";
    std::fs::write(root.join("bad.jsonl"), malformed).unwrap();
    bad.parts.push(Part {
        path: "bad.jsonl".into(),
        bytes: malformed.len(),
        records: 1,
        content_digest: source_digest(malformed),
    });
    write(&bad);
    let Outcome::Complete(quarantine) = read(None).unwrap() else {
        panic!("missing result")
    };
    assert_eq!(
        quarantine.package.quarantined_rows[0].reason_code,
        "malformed_fact"
    );
    assert_eq!(
        quarantine.package.quarantined_rows[0].locator.source_path,
        "bad.jsonl"
    );
    assert_eq!(quarantine.package.facts.len(), expected.facts.len());
    write(&input);
    std::fs::write(root.join("b.jsonl"), "changed").unwrap();
    assert_eq!(
        read(Some(&checkpoint)).unwrap_err().code,
        Code::DigestMismatch
    );
}

#[test]
fn neutral_fixture_provider_emits_distinct_black_box_fact_families() {
    let fixture = fixture_manifest();
    let expected = expected_facts();
    let bundle = fixture_bundle(FIXTURE_SOURCE_JSONL, &fixture.source_revision);
    let package = run_provider_conformance(
        &NeutralIdentityProvider {
            mode: ProviderMode::Valid,
        },
        &bundle,
        None,
    )
    .expect("neutral provider conforms");

    let provider = NeutralIdentityProvider {
        mode: ProviderMode::Valid,
    };
    let draft = provider.materialize(&bundle, None).unwrap();
    let direct =
        provider_sdk::finalize_materialization(&provider.manifest(), &bundle, draft).unwrap();
    assert_eq!(direct, package);
    assert_eq!(
        package.source_manifest_digest,
        provider_sdk::source_manifest_digest(&bundle).unwrap()
    );

    let projected = package.facts.iter().map(project_fact).collect::<Vec<_>>();
    assert_eq!(projected, expected.projected_facts);
    assert_eq!(expected.selection_predicate, fixture.selection_predicate);
    assert!(package.quarantined_rows.is_empty());
    assert!(package.diagnostics.is_empty());

    let families = package
        .facts
        .iter()
        .map(|fact| fact.fields["fact_family"].clone())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        families,
        expected
            .required_fact_families
            .into_iter()
            .collect::<BTreeSet<_>>()
    );

    let expected_source_digest = source_digest(FIXTURE_SOURCE_JSONL);
    assert!(
        package
            .facts
            .iter()
            .all(|fact| fact.source_digest == expected_source_digest)
    );
    assert!(
        package
            .facts
            .iter()
            .all(|fact| fact.locator.field_path.is_some())
    );
    assert!(
        package
            .facts
            .iter()
            .all(|fact| fact.fields["subset_predicate"] == fixture.selection_predicate)
    );
    assert!(
        package.facts.iter().all(
            |fact| fact.fields["ontology_package"] == fixture.package_bindings.ontology_package
        )
    );
    assert!(package.facts.iter().all(|fact| {
        !expected
            .excluded_record_ids
            .contains(&fact.fields["source_record_id"])
    }));
}

#[test]
fn subset_rebuilds_are_deterministic_and_declare_their_selection_predicate() {
    let fixture = fixture_manifest();
    let provider = NeutralIdentityProvider {
        mode: ProviderMode::Valid,
    };
    let base_bundle = fixture_bundle(FIXTURE_SOURCE_JSONL, &fixture.source_revision);
    let rerun_bundle = fixture_bundle(FIXTURE_SOURCE_JSONL, &fixture.source_revision);
    let expanded_source =
        FIXTURE_SOURCE_JSONL.replace("\"cohort\":\"subset-b\"", "\"cohort\":\"subset-a\"");
    let expanded_bundle = fixture_bundle(&expanded_source, "subset-a-r2");

    let base = run_provider_conformance(&provider, &base_bundle, None).expect("base build");
    let rerun = run_provider_conformance(&provider, &rerun_bundle, None).expect("rerun build");
    let expanded =
        run_provider_conformance(&provider, &expanded_bundle, None).expect("expanded build");

    assert_eq!(canonical_json(&base), canonical_json(&rerun));
    assert!(
        base.facts
            .iter()
            .all(|fact| fact.fields["subset_predicate"] == fixture.selection_predicate)
    );
    let diff = semantic_diff(&base, &expanded).expect("semantic diff");
    assert!(diff.source_manifest_digest_changed);
    assert_eq!(
        diff.added_fact_keys,
        vec![
            "identity:identifier:entity.excluded:id.synthetic.external:row-006".to_string(),
            "identity:name:entity.excluded:primary:row-006".to_string(),
            "status:entity.excluded:active:row-006".to_string(),
        ]
    );
}

#[test]
fn incompatible_bindings_missing_provenance_and_hidden_network_fail_conformance() {
    let fixture = fixture_manifest();
    let bundle = fixture_bundle(FIXTURE_SOURCE_JSONL, &fixture.source_revision);

    let compatibility = run_provider_conformance(
        &NeutralIdentityProvider {
            mode: ProviderMode::IncompatibleBindings,
        },
        &bundle,
        None,
    )
    .expect_err("incompatible vocabulary binding must fail");
    assert_eq!(
        compatibility.code,
        ProviderSdkErrorCode::CompatibilityPolicy
    );

    let provenance = run_provider_conformance(
        &NeutralIdentityProvider {
            mode: ProviderMode::MissingProvenance,
        },
        &bundle,
        None,
    )
    .expect_err("missing provenance must fail");
    assert_eq!(provenance.code, ProviderSdkErrorCode::ArtifactContract);

    let network = run_provider_conformance(
        &NeutralIdentityProvider {
            mode: ProviderMode::HiddenNetwork,
        },
        &bundle,
        None,
    )
    .expect_err("hidden network access must fail");
    assert_eq!(network.code, ProviderSdkErrorCode::OfflinePolicy);
}

#[test]
fn source_scan_keeps_provider_fixture_and_docs_domain_neutral() {
    let lower_source = PROVIDER_SDK_SOURCE.to_ascii_lowercase();
    let lower_doc = PROVIDER_SDK_DOC.to_ascii_lowercase();
    let lower_fixture = FIXTURE_SOURCE_JSONL.to_ascii_lowercase();

    for banned in ["openfigi", "sec", "loan", "issuer", "servicer"] {
        assert!(
            !contains_forbidden_word(&lower_source, banned),
            "provider sdk should not embed concrete domain term {banned}"
        );
        assert!(
            !contains_forbidden_word(&lower_doc, banned),
            "provider docs should not embed concrete domain term {banned}"
        );
        assert!(
            !contains_forbidden_word(&lower_fixture, banned),
            "neutral fixture should not embed concrete domain term {banned}"
        );
    }
}

impl FrozenSourceProvider for NeutralIdentityProvider {
    fn manifest(&self) -> ProviderManifest {
        fixture_manifest().provider_manifest
    }

    fn materialize(
        &self,
        bundle: &FrozenSourceBundle,
        _checkpoint: Option<&ProviderCheckpoint>,
    ) -> ProviderSdkResult<ProviderMaterializationDraft> {
        let fixture = fixture_manifest();
        let source_file = &bundle.files[0];
        let source_digest = bundle.manifest.files[0].content_digest.clone();

        if self.mode == ProviderMode::HiddenNetwork {
            return Ok(ProviderMaterializationDraft {
                used_source_paths: vec![source_file.path.clone()],
                attempted_network_access: true,
                facts: Vec::new(),
                quarantined_rows: Vec::new(),
                diagnostics: Vec::new(),
                checkpoint: None,
            });
        }

        let context = EmissionContext {
            fact_schema: &fixture.provider_manifest.mapping.fact_schema,
            source_path: &source_file.path,
            source_digest: &source_digest,
            selection_predicate: &fixture.selection_predicate,
            bindings: &fixture.package_bindings,
        };

        let mut facts = Vec::new();
        for (index, line) in std::str::from_utf8(&source_file.content)
            .expect("fixture source is utf-8")
            .lines()
            .enumerate()
        {
            let record_ordinal = u64::try_from(index + 1).expect("record ordinal fits u64");
            let row: NeutralSourceRow =
                serde_json::from_str(line).expect("neutral fixture row parses");
            if row.cohort != "subset-a" {
                continue;
            }

            match row.record_kind.as_str() {
                "identity_profile" => {
                    self.emit_identity_profile_facts(&row, record_ordinal, &context, &mut facts)?
                }
                "relationship" => {
                    self.emit_relationship_fact(&row, record_ordinal, &context, &mut facts)?
                }
                "exception" => {
                    self.emit_exception_fact(&row, record_ordinal, &context, &mut facts)?
                }
                other => {
                    return Err(ProviderSdkError::new(
                        ProviderSdkErrorCode::CompatibilityPolicy,
                        format!("unsupported neutral fixture record_kind {other}"),
                    ));
                }
            }
        }

        if self.mode == ProviderMode::MissingProvenance {
            let first = facts.first_mut().expect("fixture emits at least one fact");
            first.locator.line_number = 0;
        }

        Ok(ProviderMaterializationDraft {
            used_source_paths: vec![source_file.path.clone()],
            attempted_network_access: false,
            facts,
            quarantined_rows: Vec::new(),
            diagnostics: Vec::new(),
            checkpoint: None,
        })
    }
}

impl NeutralIdentityProvider {
    fn emit_identity_profile_facts(
        &self,
        row: &NeutralSourceRow,
        record_ordinal: u64,
        context: &EmissionContext<'_>,
        facts: &mut Vec<ProviderFactRecord>,
    ) -> ProviderSdkResult<()> {
        let entity_key = required_field(&row.entity_key, "entity_key")?;
        let primary_name = required_field(&row.primary_name, "primary_name")?;
        let status = required_field(&row.status, "status")?;

        self.validate_binding(
            "identity_vocabulary_package",
            &context.bindings.identity_vocabulary_package,
            &self.identity_vocabulary_package(context),
        )?;
        self.validate_binding(
            "status_vocabulary_package",
            &context.bindings.status_vocabulary_package,
            &self.status_vocabulary_package(context),
        )?;
        if row.identifier_value.is_some() {
            self.validate_binding(
                "identifier_namespace_package",
                &context.bindings.identifier_namespace_package,
                &self.identifier_namespace_package(context),
            )?;
        }

        facts.push(self.build_fact(
            FactSpec {
                fact_key: format!("identity:name:{entity_key}:primary:{}", row.record_id),
                assertion_kind: "primary_name",
                fact_family: "identity",
                entity_key: Some(entity_key),
                value: primary_name,
                vocabulary_package: &context.bindings.identity_vocabulary_package,
                namespace_package: None,
                field_path: "primary_name",
            },
            record_ordinal,
            row,
            context,
        ));

        if let Some(alias_name) = &row.alias_name {
            let alias_kind = required_field(&row.alias_kind, "alias_kind")?;
            let mut fact = self.build_fact(
                FactSpec {
                    fact_key: format!("identity:name:{entity_key}:alias:{}", row.record_id),
                    assertion_kind: "alias_name",
                    fact_family: "identity",
                    entity_key: Some(entity_key),
                    value: alias_name,
                    vocabulary_package: &context.bindings.identity_vocabulary_package,
                    namespace_package: None,
                    field_path: "alias_name",
                },
                record_ordinal,
                row,
                context,
            );
            fact.fields
                .insert("alias_kind".to_string(), alias_kind.to_string());
            facts.push(fact);
        }

        if let Some(former_name) = &row.former_name {
            facts.push(self.build_fact(
                FactSpec {
                    fact_key: format!("identity:name:{entity_key}:former:{}", row.record_id),
                    assertion_kind: "former_name",
                    fact_family: "identity",
                    entity_key: Some(entity_key),
                    value: former_name,
                    vocabulary_package: &context.bindings.identity_vocabulary_package,
                    namespace_package: None,
                    field_path: "former_name",
                },
                record_ordinal,
                row,
                context,
            ));
        }

        if let Some(identifier_value) = &row.identifier_value {
            let identifier_namespace =
                required_field(&row.identifier_namespace, "identifier_namespace")?;
            let mut fact = self.build_fact(
                FactSpec {
                    fact_key: format!(
                        "identity:identifier:{entity_key}:{identifier_namespace}:{}",
                        row.record_id
                    ),
                    assertion_kind: "identifier",
                    fact_family: "identity",
                    entity_key: Some(entity_key),
                    value: identifier_value,
                    vocabulary_package: &context.bindings.identity_vocabulary_package,
                    namespace_package: Some(&context.bindings.identifier_namespace_package),
                    field_path: "identifier_value",
                },
                record_ordinal,
                row,
                context,
            );
            fact.fields.insert(
                "identifier_namespace".to_string(),
                identifier_namespace.to_string(),
            );
            facts.push(fact);
        }

        let mut status_fact = self.build_fact(
            FactSpec {
                fact_key: format!("status:{entity_key}:{status}:{}", row.record_id),
                assertion_kind: "status",
                fact_family: "status",
                entity_key: Some(entity_key),
                value: status,
                vocabulary_package: &context.bindings.status_vocabulary_package,
                namespace_package: None,
                field_path: "status",
            },
            record_ordinal,
            row,
            context,
        );
        status_fact
            .fields
            .insert("status_code".to_string(), status.to_string());
        facts.push(status_fact);

        Ok(())
    }

    fn emit_relationship_fact(
        &self,
        row: &NeutralSourceRow,
        record_ordinal: u64,
        context: &EmissionContext<'_>,
        facts: &mut Vec<ProviderFactRecord>,
    ) -> ProviderSdkResult<()> {
        let subject_entity_key = required_field(&row.subject_entity_key, "subject_entity_key")?;
        let relation_type = required_field(&row.relation_type, "relation_type")?;
        let object_entity_key = required_field(&row.object_entity_key, "object_entity_key")?;

        let relationship_vocabulary = self.relationship_vocabulary_package(context);
        self.validate_binding(
            "relationship_vocabulary_package",
            &context.bindings.relationship_vocabulary_package,
            &relationship_vocabulary,
        )?;

        let mut fact = self.build_fact(
            FactSpec {
                fact_key: format!(
                    "relationship:{subject_entity_key}:{relation_type}:{object_entity_key}:{}",
                    row.record_id
                ),
                assertion_kind: "relationship",
                fact_family: "relationship",
                entity_key: None,
                value: relation_type,
                vocabulary_package: &relationship_vocabulary,
                namespace_package: None,
                field_path: "relation_type",
            },
            record_ordinal,
            row,
            context,
        );
        fact.fields.insert(
            "subject_entity_key".to_string(),
            subject_entity_key.to_string(),
        );
        fact.fields
            .insert("relation_type".to_string(), relation_type.to_string());
        fact.fields.insert(
            "object_entity_key".to_string(),
            object_entity_key.to_string(),
        );
        facts.push(fact);
        Ok(())
    }

    fn emit_exception_fact(
        &self,
        row: &NeutralSourceRow,
        record_ordinal: u64,
        context: &EmissionContext<'_>,
        facts: &mut Vec<ProviderFactRecord>,
    ) -> ProviderSdkResult<()> {
        let entity_key = required_field(&row.entity_key, "entity_key")?;
        let exception_code = required_field(&row.exception_code, "exception_code")?;
        let exception_detail = required_field(&row.exception_detail, "exception_detail")?;

        self.validate_binding(
            "exception_vocabulary_package",
            &context.bindings.exception_vocabulary_package,
            &self.exception_vocabulary_package(context),
        )?;

        let mut fact = self.build_fact(
            FactSpec {
                fact_key: format!("exception:{entity_key}:{exception_code}:{}", row.record_id),
                assertion_kind: "exception",
                fact_family: "exception",
                entity_key: Some(entity_key),
                value: exception_detail,
                vocabulary_package: &context.bindings.exception_vocabulary_package,
                namespace_package: None,
                field_path: "exception_code",
            },
            record_ordinal,
            row,
            context,
        );
        fact.fields
            .insert("exception_code".to_string(), exception_code.to_string());
        fact.fields
            .insert("detail".to_string(), exception_detail.to_string());
        facts.push(fact);
        Ok(())
    }

    fn build_fact(
        &self,
        spec: FactSpec<'_>,
        record_ordinal: u64,
        row: &NeutralSourceRow,
        context: &EmissionContext<'_>,
    ) -> ProviderFactRecord {
        let mut fields = std::collections::BTreeMap::from([
            (
                "assertion_kind".to_string(),
                spec.assertion_kind.to_string(),
            ),
            ("fact_family".to_string(), spec.fact_family.to_string()),
            (
                "ontology_package".to_string(),
                context.bindings.ontology_package.clone(),
            ),
            ("source_record_id".to_string(), row.record_id.clone()),
            (
                "subset_predicate".to_string(),
                context.selection_predicate.to_string(),
            ),
            ("value".to_string(), spec.value.to_string()),
            (
                "vocabulary_package".to_string(),
                spec.vocabulary_package.to_string(),
            ),
            ("as_of".to_string(), row.as_of.clone()),
        ]);
        if let Some(entity_key) = spec.entity_key {
            fields.insert("entity_key".to_string(), entity_key.to_string());
        }
        if let Some(valid_from) = &row.valid_from {
            fields.insert("valid_from".to_string(), valid_from.clone());
        }
        if let Some(valid_to) = &row.valid_to {
            fields.insert("valid_to".to_string(), valid_to.clone());
        }
        if let Some(namespace_package) = spec.namespace_package {
            fields.insert(
                "namespace_package".to_string(),
                namespace_package.to_string(),
            );
        }

        ProviderFactRecord {
            fact_key: spec.fact_key,
            fact_schema: context.fact_schema.to_string(),
            fields,
            source_digest: context.source_digest.to_string(),
            locator: SourceRecordLocator {
                source_path: context.source_path.to_string(),
                record_ordinal,
                line_number: record_ordinal,
                field_path: Some(spec.field_path.to_string()),
            },
        }
    }

    fn identity_vocabulary_package(&self, context: &EmissionContext<'_>) -> String {
        context.bindings.identity_vocabulary_package.clone()
    }

    fn relationship_vocabulary_package(&self, context: &EmissionContext<'_>) -> String {
        if self.mode == ProviderMode::IncompatibleBindings {
            "pkg.neutral.relationship_vocab@blake3:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
                .to_string()
        } else {
            context.bindings.relationship_vocabulary_package.clone()
        }
    }

    fn status_vocabulary_package(&self, context: &EmissionContext<'_>) -> String {
        context.bindings.status_vocabulary_package.clone()
    }

    fn exception_vocabulary_package(&self, context: &EmissionContext<'_>) -> String {
        context.bindings.exception_vocabulary_package.clone()
    }

    fn identifier_namespace_package(&self, context: &EmissionContext<'_>) -> String {
        context.bindings.identifier_namespace_package.clone()
    }

    fn validate_binding(&self, label: &str, expected: &str, actual: &str) -> ProviderSdkResult<()> {
        if expected == actual {
            return Ok(());
        }
        Err(ProviderSdkError::new(
            ProviderSdkErrorCode::CompatibilityPolicy,
            format!("{label} mismatch: expected {expected} but provider emitted {actual}"),
        ))
    }
}

fn fixture_manifest() -> NeutralFixtureManifest {
    serde_json::from_str(FIXTURE_MANIFEST_JSON).expect("fixture manifest parses")
}

fn expected_facts() -> NeutralExpectedFacts {
    serde_json::from_str(EXPECTED_FACTS_JSON).expect("expected facts fixture parses")
}

fn fixture_bundle(source_text: &str, source_revision: &str) -> FrozenSourceBundle {
    let fixture = fixture_manifest();
    let content = source_text.as_bytes().to_vec();
    FrozenSourceBundle {
        manifest: FrozenSourceManifest {
            manifest_version: fixture.source_manifest_version,
            source_id: fixture.source_id,
            source_version: fixture.source_version,
            source_revision: source_revision.to_string(),
            files: vec![DeclaredSourceFile {
                path: fixture.source_path.clone(),
                media_type: fixture.source_media_type,
                content_digest: source_digest(source_text),
                bytes: content.len(),
            }],
        },
        files: vec![FrozenSourceFile {
            path: fixture.source_path,
            content,
        }],
    }
}

fn source_digest(source_text: &str) -> String {
    format!("blake3:{}", blake3::hash(source_text.as_bytes()).to_hex())
}

fn project_fact(fact: &ProviderFactRecord) -> Value {
    let mut object = Map::new();
    object.insert("fact_key".to_string(), Value::String(fact.fact_key.clone()));
    insert_field(&mut object, "fact_family", fact);
    insert_field(&mut object, "assertion_kind", fact);
    insert_field(&mut object, "entity_key", fact);
    insert_field(&mut object, "subject_entity_key", fact);
    insert_field(&mut object, "relation_type", fact);
    insert_field(&mut object, "object_entity_key", fact);
    insert_field(&mut object, "value", fact);
    insert_field(&mut object, "status_code", fact);
    insert_field(&mut object, "exception_code", fact);
    insert_field(&mut object, "detail", fact);
    insert_field(&mut object, "alias_kind", fact);
    insert_field(&mut object, "identifier_namespace", fact);
    insert_field(&mut object, "subset_predicate", fact);
    insert_field(&mut object, "ontology_package", fact);
    insert_field(&mut object, "vocabulary_package", fact);
    insert_field(&mut object, "namespace_package", fact);
    insert_field(&mut object, "source_record_id", fact);
    insert_field(&mut object, "as_of", fact);
    insert_field(&mut object, "valid_from", fact);
    insert_field(&mut object, "valid_to", fact);
    object.insert(
        "source_path".to_string(),
        Value::String(fact.locator.source_path.clone()),
    );
    if let Some(field_path) = &fact.locator.field_path {
        object.insert("field_path".to_string(), Value::String(field_path.clone()));
    }
    Value::Object(object)
}

fn insert_field(object: &mut Map<String, Value>, key: &str, fact: &ProviderFactRecord) {
    if let Some(value) = fact.fields.get(key) {
        object.insert(key.to_string(), Value::String(value.clone()));
    }
}

fn canonical_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("value serializes")
}

fn required_field<'a>(value: &'a Option<String>, field: &str) -> ProviderSdkResult<&'a str> {
    value.as_deref().ok_or_else(|| {
        ProviderSdkError::new(
            ProviderSdkErrorCode::CompatibilityPolicy,
            format!("neutral fixture row is missing required field {field}"),
        )
    })
}

fn contains_forbidden_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|character: char| !character.is_ascii_alphanumeric() && character != '_')
        .any(|token| token == needle)
}
