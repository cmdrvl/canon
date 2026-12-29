#![forbid(unsafe_code)]

#[path = "../src/provider_sdk.rs"]
mod provider_sdk;

use provider_sdk::{
    CheckpointUnit, DeclaredSourceFile, DuplicateFactPolicy, FrozenSourceBundle, FrozenSourceFile,
    FrozenSourceManifest, FrozenSourceProvider, ProviderBuildLimits, ProviderBuildPolicies,
    ProviderCapability, ProviderCheckpoint, ProviderDiagnostic, ProviderDiagnosticSeverity,
    ProviderFactRecord, ProviderLicenseContract, ProviderManifest, ProviderMappingContract,
    ProviderMaterializationDraft, ProviderMaterializationPackage, ProviderParserContract,
    ProviderQuarantineRow, ProviderSdkErrorCode, ProviderSdkResult, SourceFormat,
    SourceRecordLocator, UndeclaredFilePolicy, provider_manifest_schema_version,
    run_provider_conformance, semantic_diff,
};
use serde_json::Value;
use std::collections::BTreeMap;

const SCHEMA_JSON: &str = include_str!("../schemas/canon.provider.manifest.v1.schema.json");
const MODULE_SOURCE: &str = include_str!("../src/provider_sdk.rs");

mod indexed {
    use canon::registry::provider_index::{Reader, Selector, join, refresh};
    use serde_json::{Value, json};
    use std::{
        fs,
        path::{Path, PathBuf},
        process::Command,
    };

    fn digest(bytes: &[u8]) -> String {
        format!("blake3:{}", blake3::hash(bytes))
    }

    fn package(
        root: &Path,
        revision: &str,
        records: &[(&str, &str, &str, &str)],
        delta: Option<(&str, u64)>,
    ) -> PathBuf {
        let dir = root.join(revision);
        fs::create_dir(&dir).unwrap();
        let mut input: Value = serde_json::from_str(include_str!(
            "fixtures/providers/neutral-identity/portable/input.json"
        ))
        .unwrap();
        let profile = include_bytes!("fixtures/providers/neutral-identity/portable/profile.yaml");
        fs::write(dir.join("profile.yaml"), profile).unwrap();
        input["source_manifest"]["source_revision"] = json!(revision);
        if let Some((previous, sequence)) = delta {
            input["delta"] =
                json!({"previous":previous,"sequence":sequence,"deletion":"explicit_tombstone"});
        }
        let mut source = String::new();
        let mut facts = Vec::new();
        for (index, (id, key, candidate, operation)) in records.iter().enumerate() {
            let mut row = json!({"record_id":id,"record_kind":"identity_profile","cohort":"subset-a",
                "entity_key":candidate,"primary_name":id,"identifier_namespace":"id.synthetic.external",
                "identifier_value":key,"as_of":"2026-03-01","veto":"false","effective_from":"2026-02-01"});
            if !operation.is_empty() {
                row["operation"] = json!(operation);
            }
            if *id == "Parent second" {
                row["primary_name"] = json!("Parent");
                row["effective_from"] = json!("2025-01-01");
                row["effective_to"] = json!("2025-06-01");
                row["end_bound"] = json!("exclusive");
            }
            if *id == "Expired" {
                row["effective_to"] = json!("2026-03-01");
                row["end_bound"] = json!("exclusive");
            }
            if id == &"malformed" {
                row["effective_to"] = json!(20260301);
            }
            source.push_str(&row.to_string());
            source.push('\n');
            if id == &"malformed" {
                row.as_object_mut().unwrap().remove("effective_to");
            }
            row["value"] = json!(key);
            facts.push(json!({"fact_key":id,"fact_schema":input["provider_manifest"]["mapping"]["fact_schema"],
                "locator":{"source_path":"source.jsonl","line_number":index+1,"record_ordinal":index+1,"field_path":"identifier_value"},
                "fields":row}));
        }
        let source_digest = digest(source.as_bytes());
        let mut rows = String::new();
        for mut fact in facts {
            fact["source_digest"] = json!(source_digest);
            rows.push_str(&fact.to_string());
            rows.push('\n');
        }
        input["source_manifest"]["files"][0]["content_digest"] = json!(source_digest);
        input["source_manifest"]["files"][0]["bytes"] = json!(source.len());
        input["parts"] = json!([{"path":"facts.jsonl","records":records.len(),"bytes":rows.len(),"content_digest":digest(rows.as_bytes())}]);
        let limits = &mut input["provider_manifest"]["limits"];
        limits["max_rows"] = json!(records.len().max(64));
        limits["max_facts"] = json!(records.len().max(64));
        limits["max_input_bytes"] = json!(source.len() + rows.len());
        fs::write(dir.join("source.jsonl"), source).unwrap();
        fs::write(dir.join("facts.jsonl"), rows).unwrap();
        let manifest = dir.join("input.json");
        fs::write(&manifest, input.to_string()).unwrap();
        manifest
    }

    fn install(
        database: &Path,
        manifest: &Path,
    ) -> canon::provider_sdk::ProviderSdkResult<canon::registry::provider_index::Snapshot> {
        refresh(database, manifest, &manifest.with_file_name("profile.yaml"))
    }

    #[test]
    fn two_frozen_cuts_project_shared_keys_roles_and_vetoes_through_session_commit() {
        use canon::providers::reconcile::*;
        use canon::registry::projection::{FrozenSide, reconcile_frozen};
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let left = package(
            dir,
            "alpha",
            &[
                ("Parent", "A", "B", ""),
                ("Parent second", "A", "B", ""),
                ("Name one", "C", "X", ""),
                ("Other", "D", "Y", ""),
            ],
            None,
        );
        let right = package(
            dir,
            "beta",
            &[
                ("Child", "B", "Z", ""),
                ("Name two", "C", "X", ""),
                ("Distinct", "E", "Y", ""),
            ],
            None,
        );
        let mut input: Value = serde_json::from_slice(&fs::read(&right).unwrap()).unwrap();
        let shared = input["origin_ids"].clone();
        input["provider_manifest"]["provider_id"] = json!("pkg.neutral.second");
        input["source_manifest"]["source_id"] = json!("second_directory");
        input["origin_ids"] = json!(["second_directory"]);
        fs::write(&right, input.to_string()).unwrap();
        let map = |tag: &str, kind, left_field: &str, right_field: &str, role: Option<&str>| {
            ProviderReconcileFieldMap {
                map_id: format!("pkg.neutral:{tag}"),
                evidence_kind: kind,
                left_provider_id: "pkg.neutral.identity_provider".into(),
                right_provider_id: "pkg.neutral.second".into(),
                left_namespace: "key:id.synthetic.external".into(),
                right_namespace: "key:id.synthetic.external".into(),
                left_type_ref: "grain:organisation".into(),
                right_type_ref: "grain:organisation".into(),
                left_scope_id: "scope:subset-a".into(),
                right_scope_id: "scope:subset-a".into(),
                left_field_path: left_field.into(),
                right_field_path: right_field.into(),
                comparator: ReconcileFieldComparator::Exact,
                relationship_term_id: role.map(String::from),
            }
        };
        let declared = ProviderReconcilePackage {
            version: provider_reconcile_schema_version().into(),
            package_id: "pkg.neutral.crosswalk".into(),
            package_version: "1.0.0".into(),
            documentation: vec![],
            field_maps: vec![
                map(
                    "identities",
                    ReconcileEvidenceKind::ProposedIdentity,
                    "native_id",
                    "native_id",
                    None,
                ),
                map(
                    "parents",
                    ReconcileEvidenceKind::ProposedRelationship,
                    "entity_key",
                    "native_id",
                    Some("pkg.neutral:parent_of"),
                ),
                map(
                    "distinct",
                    ReconcileEvidenceKind::CannotLink,
                    "entity_key",
                    "entity_key",
                    None,
                ),
            ],
            evidence_policy: ProviderReconcileEvidencePolicy {
                stale_after_days: 30,
                unsafe_namespace_policy: UnsafeNamespacePolicy::Abstain,
                unsafe_scope_policy: UnsafeScopePolicy::Abstain,
                unsafe_type_policy: UnsafeTypePolicy::Abstain,
                missing_link_policy: MissingLinkPolicy::Review,
                one_to_many_policy: OneToManyPolicy::Review,
                stale_link_policy: StaleLinkPolicy::Review,
                conflict_policy: ConflictPolicy::Review,
                registry_write_policy: RegistryWritePolicy::NeverImplicit,
            },
        };
        let reconcile = |left: &Path, right: &Path, declared: &ProviderReconcilePackage| {
            let digest = provider_reconcile_package_digest(declared).unwrap();
            let maps: Vec<_> = declared
                .field_maps
                .iter()
                .map(|map| ProviderReconcileMapRef {
                    package_digest: digest.clone(),
                    map_id: map.map_id.clone(),
                })
                .collect();
            reconcile_frozen(
                FrozenSide {
                    manifest: left,
                    profile: &left.with_file_name("profile.yaml"),
                },
                FrozenSide {
                    manifest: right,
                    profile: &right.with_file_name("profile.yaml"),
                },
                declared,
                &maps,
                2,
            )
        };
        let project = |right: &Path| reconcile(&left, right, &declared).unwrap();
        let independent = |label: &str, rows: &[(&str, &str, &str, &str)]| {
            let path = package(dir, label, rows, None);
            let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            manifest["provider_manifest"]["provider_id"] = json!("pkg.neutral.second");
            manifest["source_manifest"]["source_id"] = json!("second_directory");
            manifest["origin_ids"] = json!(["second_directory"]);
            fs::write(&path, manifest.to_string()).unwrap();
            path
        };
        let expired = independent("expired", &[("Expired", "C", "W", "")]);
        let result = project(&expired);
        assert_eq!(result.withheld["outside_validity"], 1);
        assert!(result.observations.is_empty());
        for count in [2, 3] {
            let alternatives = [
                ("Candidate", "C", "X", ""),
                ("Second", "F", "X", ""),
                ("Third", "G", "X", ""),
            ];
            let path = independent(&format!("alternatives-{count}"), &alternatives[..count]);
            let result = project(&path);
            assert_eq!(result.withheld["conflicting_link"], 1);
            assert!(result.observations.is_empty());
        }
        let partner = independent("partner", &[("Partner", "X", "Z", "")]);
        let mut manifest: Value = serde_json::from_slice(&fs::read(&partner).unwrap()).unwrap();
        let original = "id.synthetic.external";
        let other = "id.synthetic.partner";
        let read = |file: &str| {
            fs::read_to_string(partner.with_file_name(file))
                .unwrap()
                .replace(original, other)
        };
        let profile = read("profile.yaml");
        let source = read("source.jsonl");
        let part = read("facts.jsonl").replace(
            manifest["source_manifest"]["files"][0]["content_digest"]
                .as_str()
                .unwrap(),
            &digest(source.as_bytes()),
        );
        for (file, bytes) in [
            ("profile.yaml", &profile),
            ("source.jsonl", &source),
            ("facts.jsonl", &part),
        ] {
            fs::write(partner.with_file_name(file), bytes).unwrap();
        }
        manifest["profile_blake3"] = json!(digest(profile.as_bytes()));
        manifest["source_manifest"]["files"][0]["content_digest"] =
            json!(digest(source.as_bytes()));
        manifest["source_manifest"]["files"][0]["bytes"] = json!(source.len());
        manifest["parts"][0]["content_digest"] = json!(digest(part.as_bytes()));
        manifest["parts"][0]["bytes"] = json!(part.len());
        fs::write(&partner, manifest.to_string()).unwrap();
        let mut crosswalk = declared.clone();
        crosswalk.field_maps.truncate(1);
        crosswalk.field_maps[0].right_namespace = format!("key:{other}");
        crosswalk.field_maps[0].left_field_path = "entity_key".into();
        let shared_field = reconcile(&left, &partner, &crosswalk).unwrap();
        assert_eq!(shared_field.evidence.len(), 1);
        assert_eq!(shared_field.evidence[0]["type"], "attribute_agreement");
        let native = package(dir, "native", &[("Bare", "X", "A", "")], None);
        let mut bare: Value = serde_json::from_slice(&fs::read(&native).unwrap()).unwrap();
        let policy = fs::read_to_string(native.with_file_name("profile.yaml"))
            .unwrap()
            .replace("entity_key", "identifier_value");
        bare["profile_blake3"] = json!(digest(policy.as_bytes()));
        fs::write(native.with_file_name("profile.yaml"), policy).unwrap();
        fs::write(&native, bare.to_string()).unwrap();
        crosswalk.field_maps[0].left_field_path = "identifier_value".into();
        assert!(reconcile(&native, &partner, &crosswalk).is_err());
        let mut unsafe_map = declared.clone();
        unsafe_map.field_maps[0].left_field_path = "jurisdiction".into();
        unsafe_map.field_maps[0].right_field_path = "jurisdiction".into();
        assert!(reconcile(&left, &right, &unsafe_map).is_err());
        let deleted = package(dir, "deleted", &[("Former", "C", "X", "delete")], None);
        assert!(reconcile(&deleted, &right, &declared).is_err());
        let conflicting = project(&right);
        assert!(conflicting.evidence.iter().all(|e| e["type"] != "same_key"));
        assert_eq!(conflicting.withheld["conflicting_link"], 2);
        let mut right_input = input.clone();
        right_input["origin_ids"] = shared;
        fs::write(&right, right_input.to_string()).unwrap();
        let copied = project(&right);
        assert!(copied.evidence.is_empty() && copied.observations.is_empty());
        assert_eq!(copied.withheld["shared_origin"], 4);
        fs::write(&right, input.to_string()).unwrap();
        let second = independent(
            "fresh",
            &[
                ("Child", "B", "Z", ""),
                ("Name two", "C", "W", ""),
                ("Distinct", "E", "Y", ""),
            ],
        );
        let projected = project(&second);
        assert_eq!(projected.evidence.len(), 4);
        assert_eq!(projected.observations.len(), 7);
        for kind in ["same_key", "related", "distinct"] {
            assert_eq!(
                projected
                    .evidence
                    .iter()
                    .filter(|e| e["type"] == kind)
                    .count(),
                if kind == "related" { 2 } else { 1 }
            );
        }
        for (file, rows) in [
            ("observations.jsonl", &projected.observations),
            ("evidence.jsonl", &projected.evidence),
        ] {
            let data: String = rows.iter().map(|row| format!("{row}\n")).collect();
            fs::write(dir.join(file), data).unwrap();
        }
        fs::write(dir.join("rules.yaml"),"version: canon.entity.session.rules.v1\nkeys:\n  authoritative: [id.synthetic.external]\ntier_a:\n  evidence_types: [same_key, asserted_alias]\ntier_b:\n  eligible_evidence_types: [attribute_agreement]\n  min_distinct_evidence_types: 2\n  min_distinct_lineages: 2\nstandalone:\n  mint_when_authoritative_key: true\n").unwrap();
        let run = |args: &[&str]| {
            let output = Command::new(env!("CARGO_BIN_EXE_canon"))
                .current_dir(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{args:?} {}",
                String::from_utf8_lossy(&output.stdout)
            );
            serde_json::from_slice::<Value>(&output.stdout).unwrap()
        };
        run(&[
            "session",
            "init",
            "--registry",
            "registry",
            "--registry-id",
            "firms",
            "--prefix",
            "ORG",
            "--zero-pad",
            "3",
            "--goal",
            "Frozen identity",
            "--work-dir",
            "session",
        ]);
        assert_eq!(
            run(&["session", "ingest", "session", "observations.jsonl"])["accepted"],
            7
        );
        assert_eq!(
            run(&["session", "assert", "session", "evidence.jsonl"])["accepted"],
            4
        );
        let solve = run(&["session", "solve", "session", "--rules", "rules.yaml"]);
        assert_eq!(solve["summary"]["cluster_count"], 5, "{solve}");
        assert_eq!(solve["summary"]["relations"], 2);
        let committed = run(&["session", "commit", "session", "--next-version", "0.1.0"]);
        assert_eq!(committed["relations_written"], 2);
        assert_eq!(committed["cannot_link_written"], 1);
        let relations = fs::read_to_string(dir.join("registry/relations.jsonl")).unwrap();
        let periods: Vec<Value> = relations
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(periods.len(), 2);
        assert_eq!(periods[0]["subject"], periods[1]["subject"]);
        assert!(
            periods
                .iter()
                .any(|p| p["valid_time"]["end_at"] == "2025-06-01T00:00:00Z"
                    && p["valid_time"]["end_bound"] == "exclusive")
        );
        run(&[
            "session",
            "export",
            "session",
            "--format",
            "evidence-closure",
            "--out",
            "closures",
        ]);
        fs::write(dir.join("lookup.jsonl"),"{\"name\":\"Name one\"}\n{\"name\":\"Name two\"}\n{\"name\":\"Other\"}\n{\"name\":\"Distinct\"}\n").unwrap();
        let result = run(&[
            "lookup.jsonl",
            "--registry",
            "registry",
            "--column",
            "name",
            "--explicit",
            "--plain-json-values",
            "--no-witness",
        ]);
        let ids: std::collections::BTreeMap<_, _> = result["mappings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["input"].as_str().unwrap(),
                    m["canonical_id"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(ids["Name one"], ids["Name two"]);
        assert_ne!(ids["Other"], ids["Distinct"]);
        run(&[
            "session",
            "init",
            "--registry",
            "registry",
            "--registry-id",
            "firms",
            "--goal",
            "Day two",
            "--work-dir",
            "later",
        ]);
        run(&["session", "ingest", "later", "observations.jsonl"]);
        // A fresh session gets only the competing claim. The original veto
        // must survive publication in registry memory.
        let veto = projected
            .evidence
            .iter()
            .find(|e| e["type"] == "distinct")
            .unwrap();
        let alias = json!({"left":veto["left"],"right":veto["right"],"type":"asserted_alias",
            "basis":{"rule":"reviewer claims same firm"},"asserted_by":"human:reviewer",
            "source":{"channel":"review","id":"reviewer"}});
        fs::write(dir.join("competing.jsonl"), format!("{alias}\n")).unwrap();
        run(&["session", "assert", "later", "competing.jsonl"]);
        let later = run(&["session", "solve", "later", "--rules", "rules.yaml"]);
        assert_eq!(later["summary"]["contradiction"], 1, "{later}");
        assert_eq!(
            later["contradictions"][0]["reason"], "registry_cannot_link",
            "{later}"
        );
        println!(
            "comparisons={} reviews={} selected={} published={}",
            projected.report.comparisons,
            projected.report.review_states.len(),
            projected.evidence.len(),
            ids.len()
        );
    }

    #[test]
    fn unchanged_parts_and_cached_joins_survive_ordered_deltas() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let db = dir.join("index.sqlite");
        let stable = package(dir, "stable", &[("three", "C", "stable", "upsert")], None);
        let add_stable = |manifest: &Path| {
            let mut input: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
            let fixed: Value = serde_json::from_slice(&fs::read(&stable).unwrap()).unwrap();
            let mut source = fixed["source_manifest"]["files"][0].clone();
            source["path"] = json!("stable.jsonl");
            let rows = fs::read_to_string(stable.with_file_name("facts.jsonl"))
                .unwrap()
                .replace("source.jsonl", "stable.jsonl");
            let mut part = fixed["parts"][0].clone();
            part["path"] = json!("fixed.jsonl");
            part["content_digest"] = json!(digest(rows.as_bytes()));
            part["bytes"] = json!(rows.len());
            fs::copy(
                stable.with_file_name("source.jsonl"),
                manifest.with_file_name("stable.jsonl"),
            )
            .unwrap();
            fs::write(manifest.with_file_name("fixed.jsonl"), rows).unwrap();
            input["source_manifest"]["files"]
                .as_array_mut()
                .unwrap()
                .push(source);
            input["parts"].as_array_mut().unwrap().push(part);
            input["provider_manifest"]["limits"]["max_input_bytes"] = json!(8192);
            fs::write(manifest, input.to_string()).unwrap();
        };
        let base = package(dir, "base", &[("one", "A", "prior", "")], None);
        add_stable(&base);
        let first = install(&db, &base).unwrap();
        assert_eq!(first.changed_parts, 2);
        let selectors = [
            Selector::Key("A"),
            Selector::Key("B"),
            Selector::Key("C"),
            Selector::Candidate("prior"),
            Selector::Candidate("next"),
            Selector::Candidate("stable"),
        ];
        for selector in selectors {
            assert!(!join(&db, &first.snapshot, selector, 2).unwrap().cache_hit);
        }
        let bad = package(
            dir,
            "bad",
            &[("malformed", "B", "next", "upsert")],
            Some((&first.snapshot, 1)),
        );
        assert!(install(&db, &bad).is_err());
        assert!(
            join(&db, &first.snapshot, Selector::Key("A"), 2)
                .unwrap()
                .cache_hit
        );
        let moved = [("one", "B", "next", "upsert")];
        let delta = package(dir, "move", &moved, Some((&first.snapshot, 1)));
        let second = install(&db, &delta).unwrap();
        assert_eq!(second.changed_parts, 1);
        for (selector, count, cached) in [
            (Selector::Key("A"), 0, false),
            (Selector::Key("B"), 1, false),
            (Selector::Key("C"), 1, true),
            (Selector::Candidate("prior"), 0, false),
            (Selector::Candidate("next"), 1, false),
            (Selector::Candidate("stable"), 1, true),
        ] {
            let matches = join(&db, &second.snapshot, selector, 2).unwrap();
            assert_eq!(matches.snapshot, second.snapshot);
            assert_eq!(matches.facts.len(), count);
            assert_eq!(matches.cache_hit, cached);
            assert_eq!(matches.postings_visited, if cached { 0 } else { count });
        }
        let full = package(dir, "full", &moved, None);
        add_stable(&full);
        let third = install(&db, &full).unwrap();
        assert_eq!(third.changed_parts, 0);
        assert_eq!(third.changed_records, 0);
        assert!(
            join(&db, &third.snapshot, Selector::Key("C"), 2)
                .unwrap()
                .cache_hit
        );
        let changed = package(dir, "profile", &moved, None);
        add_stable(&changed);
        let profile = changed.with_file_name("profile.yaml");
        let bytes = format!(
            "# updated profile\n{}",
            fs::read_to_string(&profile).unwrap()
        );
        fs::write(&profile, &bytes).unwrap();
        let mut input: Value = serde_json::from_slice(&fs::read(&changed).unwrap()).unwrap();
        input["profile_blake3"] = json!(digest(bytes.as_bytes()));
        fs::write(&changed, input.to_string()).unwrap();
        let fourth = install(&db, &changed).unwrap();
        assert_eq!(fourth.changed_records, 0);
        assert!(
            !join(&db, &fourth.snapshot, Selector::Key("C"), 2)
                .unwrap()
                .cache_hit
        );
    }

    #[test]
    fn provider_index_preserves_old_readers_and_rejects_gaps_and_partial_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let db = dir.join("index.sqlite");
        let original = package(
            dir,
            "original",
            &[
                ("one", "A", "shared", ""),
                ("two", "A", "shared", ""),
                ("three", "C", "untouched", ""),
            ],
            None,
        );
        let first = install(&db, &original).unwrap();
        // A previously created index can lack the join cache. Replaying the
        // identical manifest must install the schema even on a snapshot hit.
        let existing = rusqlite::Connection::open(&db).unwrap();
        existing
            .execute("ALTER TABLE joins RENAME TO prior_cache", [])
            .unwrap();
        drop(existing);
        assert!(join(&db, &first.snapshot, Selector::Key("A"), 2).is_err());
        let cached = install(&db, &original).unwrap();
        assert!(cached.cache_hit);
        assert_eq!(
            join(&db, &first.snapshot, Selector::Key("A"), 2)
                .unwrap()
                .facts
                .len(),
            2
        );
        assert_eq!(cached.changed_records, 0);
        assert_eq!(cached.changed_parts, 0);
        let old = Reader::open(&db, &first.snapshot).unwrap();
        assert_eq!(old.lookup(Selector::Key("A"), 2).unwrap().facts.len(), 2);
        let change = [
            ("one", "B", "new", "upsert"),
            ("two", "A", "shared", "delete"),
        ];
        let gap = package(dir, "gap", &change, Some((&first.snapshot, 2)));
        assert!(install(&db, &gap).is_err());
        let broken = package(
            dir,
            "broken",
            &[change[0], ("unknown", "A", "shared", "delete")],
            Some((&first.snapshot, 1)),
        );
        assert!(install(&db, &broken).is_err());
        let intact = Reader::open(&db, &first.snapshot).unwrap();
        assert_eq!(intact.lookup(Selector::Key("A"), 2).unwrap().facts.len(), 2);
        assert!(
            intact
                .lookup(Selector::Key("B"), 2)
                .unwrap()
                .facts
                .is_empty()
        );
        let update = package(dir, "update", &change, Some((&first.snapshot, 1)));
        #[cfg(debug_assertions)]
        {
            let status = Command::new(env!("CARGO_BIN_EXE_canon"))
                .current_dir(dir)
                .args([
                    "registry",
                    "provider-index",
                    "--database",
                    "index.sqlite",
                    "--input-manifest",
                    "update/input.json",
                    "--profile",
                    "update/profile.yaml",
                ])
                .env("CANON_TEST_INTERRUPT_PROVIDER_INDEX", "before_commit")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(86));
            let restarted = Reader::open(&db, &first.snapshot).unwrap();
            assert_eq!(
                restarted.lookup(Selector::Key("A"), 2).unwrap().facts.len(),
                2
            );
            assert!(
                restarted
                    .lookup(Selector::Key("B"), 2)
                    .unwrap()
                    .facts
                    .is_empty()
            );
        }
        let next = std::thread::scope(|scope| {
            let one = scope.spawn(|| install(&db, &update).unwrap());
            let two = scope.spawn(|| install(&db, &update).unwrap());
            let a = one.join().unwrap();
            let b = two.join().unwrap();
            assert_eq!(a.snapshot, b.snapshot);
            assert_ne!(a.cache_hit, b.cache_hit);
            if a.cache_hit { b } else { a }
        });
        assert_eq!(next.changed_records, 2);
        assert_eq!(next.tombstones, 1);
        assert!(install(&db, &update).unwrap().cache_hit);
        assert!(install(&db, &gap).is_err());
        let foreign = dir.join("foreign.sqlite");
        let conn = rusqlite::Connection::open(&foreign).unwrap();
        conn.execute("CREATE TABLE user_data (id TEXT PRIMARY KEY)", [])
            .unwrap();
        assert!(install(&foreign, &original).is_err());
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='table'",
                [],
                |r| r.get::<_, u64>(0)
            )
            .unwrap(),
            1
        );
        assert_eq!(old.lookup(Selector::Key("A"), 2).unwrap().facts.len(), 2);
        assert!(old.lookup(Selector::Key("B"), 2).unwrap().facts.is_empty());
        assert!(Reader::open(&db, &first.snapshot).is_err());
        let clean = package(
            dir,
            "clean",
            &[("one", "B", "new", ""), ("three", "C", "untouched", "")],
            None,
        );
        let clean_db = dir.join("clean.sqlite");
        let rebuilt = install(&clean_db, &clean).unwrap();
        let other = Reader::open(&clean_db, &rebuilt.snapshot).unwrap();
        for _ in 0..2 {
            let current = Reader::open(&db, &next.snapshot).unwrap();
            let changed = current.changed_selectors().unwrap();
            assert_eq!(
                changed.keys,
                std::collections::BTreeSet::from(["A".into(), "B".into()])
            );
            assert_eq!(
                changed.candidates,
                std::collections::BTreeSet::from(["new".into(), "shared".into()])
            );
            for (key, count) in [("A", 0), ("B", 1), ("C", 1)] {
                let actual = current.lookup(Selector::Key(key), 2).unwrap();
                let expected = other.lookup(Selector::Key(key), 2).unwrap();
                assert_eq!(actual.facts.len(), count);
                assert_eq!(
                    actual
                        .facts
                        .iter()
                        .map(|f| (&f.fact_key, &f.fields["value"]))
                        .collect::<Vec<_>>(),
                    expected
                        .facts
                        .iter()
                        .map(|f| (&f.fact_key, &f.fields["value"]))
                        .collect::<Vec<_>>()
                );
            }
            assert!(
                current
                    .lookup(Selector::Candidate("shared"), 2)
                    .unwrap()
                    .facts
                    .is_empty()
            );
            assert_eq!(
                current.lookup(Selector::Candidate("new"), 2).unwrap().facts[0].fact_key,
                "one"
            );
        }
    }

    #[test]
    fn provider_index_cli_stops_at_the_first_excess_posting() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let ids = (0..4096)
            .map(|i| format!("record-{i:04}"))
            .collect::<Vec<_>>();
        let rows = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                (
                    id.as_str(),
                    id.as_str(),
                    if i < 8 { "hot" } else { id.as_str() },
                    "",
                )
            })
            .collect::<Vec<_>>();
        let manifest = package(dir, "skew", &rows, None);
        let call = |args: &[&str], code: i32| {
            let executable = env!("CARGO_BIN_EXE_canon");
            let mut command = if cfg!(target_os = "macos") && code == 0 {
                let mut timed = Command::new("/usr/bin/time");
                timed.args(["-l", executable]);
                timed
            } else {
                Command::new(executable)
            };
            let out = command
                .current_dir(dir)
                .args(["registry", "provider-index", "--database", "index.sqlite"])
                .args(args)
                .output()
                .unwrap();
            assert_eq!(
                out.status.code(),
                Some(code),
                "{} {}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            #[cfg(target_os = "macos")]
            if code == 0 {
                let timing = String::from_utf8_lossy(&out.stderr);
                let rss = timing
                    .lines()
                    .find(|line| line.contains("maximum resident set size"))
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                assert!(rss > 0);
                println!("{} peak_rss_bytes={rss}", args[0]);
            }
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        };
        let snapshot = call(
            &[
                "--input-manifest",
                manifest.to_str().unwrap(),
                "--profile",
                "skew/profile.yaml",
            ],
            0,
        );
        let pin = snapshot["snapshot"].as_str().unwrap();
        let hit = call(
            &["--snapshot", pin, "--candidate", "hot", "--max-fanout", "8"],
            0,
        );
        assert_eq!(hit["complete"], true);
        assert_eq!(hit["facts"].as_array().unwrap().len(), 8);
        assert_eq!(hit["postings_visited"], 8);
        let overflow = call(
            &["--snapshot", pin, "--candidate", "hot", "--max-fanout", "7"],
            0,
        );
        assert_eq!(overflow["complete"], false);
        assert_eq!(overflow["facts"], json!([]));
        assert_eq!(overflow["postings_visited"], 8);
        let exact = call(&["--snapshot", pin, "--key", "record-4095"], 0);
        assert_eq!(exact["postings_visited"], 1);
        assert_eq!(exact["facts"][0]["fact_key"], "record-4095");
        let repeated = call(
            &[
                "--input-manifest",
                manifest.to_str().unwrap(),
                "--profile",
                "skew/profile.yaml",
            ],
            0,
        );
        assert_eq!(repeated["cache_hit"], true);
        assert_eq!(repeated["snapshot"], pin);
        let conn = rusqlite::Connection::open(dir.join("index.sqlite")).unwrap();
        for field in ["key_value", "candidate"] {
            let plan=conn.query_row(&format!("EXPLAIN QUERY PLAN SELECT fact,digest FROM records WHERE {field}=? AND stop IS NULL ORDER BY id LIMIT ?"),
                rusqlite::params!["hot",9],|row|row.get::<_,String>(3)).unwrap();
            assert!(plan.starts_with("SEARCH records USING INDEX"), "{plan}");
        }
        assert_eq!(
            call(&["--snapshot", "other", "--key", "record-4095"], 2)["refusal"]["code"],
            "E_PARSE"
        );
        println!(
            "records=4096 changed_parts={} peak_buffered_records={} hot_visited={} overflow_visited={} exact_visited={} cache_hit={}",
            snapshot["changed_parts"],
            snapshot["peak_buffered_records"],
            hit["postings_visited"],
            overflow["postings_visited"],
            exact["postings_visited"],
            repeated["cache_hit"]
        );
    }
}

#[test]
fn schema_declares_frozen_source_offline_materializer_boundary() {
    let schema: Value = serde_json::from_str(SCHEMA_JSON).expect("schema parses");
    assert_eq!(schema["title"], provider_manifest_schema_version());
    assert_eq!(
        schema["properties"]["schema_version"]["const"],
        provider_manifest_schema_version()
    );
    assert_eq!(schema["x-canon-contract"]["offline_build_only"], true);
    assert_eq!(schema["x-canon-contract"]["no_undeclared_file_reads"], true);
    assert_eq!(schema["x-canon-contract"]["semantic_diff_required"], true);
}

#[test]
fn external_fixture_provider_passes_conformance_without_core_changes() {
    let provider = FixtureProvider;
    let bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|ok\n",
        "rev-a",
    );

    let package = run_provider_conformance(&provider, &bundle, None).expect("provider conforms");
    assert_eq!(
        package.source_manifest_digest,
        provider_sdk::source_manifest_digest(&bundle).unwrap()
    );
    assert_eq!(package.provider_id, "pkg.synthetic.provider");
    assert_eq!(package.facts.len(), 2);
    assert!(package.quarantined_rows.is_empty());
    assert_eq!(package.facts[0].locator.source_path, "records.pipe");
}

#[test]
fn malformed_records_and_schema_drift_become_quarantine_and_diagnostics() {
    let provider = FixtureProvider;
    let malformed = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nbroken|row\n",
        "rev-b",
    );
    let malformed_package =
        run_provider_conformance(&provider, &malformed, None).expect("malformed build completes");
    assert_eq!(malformed_package.facts.len(), 1);
    assert_eq!(malformed_package.quarantined_rows.len(), 1);
    assert_eq!(
        malformed_package.quarantined_rows[0].reason_code,
        "malformed_record"
    );

    let drifted = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|mode\nr1|fact.synthetic|alpha|north|ok\n",
        "rev-c",
    );
    let drifted_package =
        run_provider_conformance(&provider, &drifted, None).expect("schema drift build completes");
    assert!(drifted_package.facts.is_empty());
    assert_eq!(drifted_package.diagnostics.len(), 1);
    assert_eq!(drifted_package.diagnostics[0].code, "schema_drift");
}

#[test]
fn duplicate_facts_are_quarantined_deterministically() {
    let provider = FixtureProvider;
    let bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|alpha|north|ok\n",
        "rev-d",
    );
    let package =
        run_provider_conformance(&provider, &bundle, None).expect("duplicate build completes");
    assert_eq!(package.facts.len(), 1);
    assert_eq!(package.quarantined_rows.len(), 1);
    assert_eq!(
        package.quarantined_rows[0].reason_code,
        "duplicate_fact_key"
    );
    assert_eq!(
        package.quarantined_rows[0].quarantine_key,
        "duplicate:fact.synthetic:alpha:north"
    );
}

#[test]
fn interruption_and_resume_use_checkpointed_record_ordinals() {
    let provider = FixtureProvider;
    let bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|ok\nr3|fact.synthetic|gamma|clear|ok\n",
        "rev-e",
    );
    let checkpoint = ProviderCheckpoint {
        source_path: "records.pipe".to_string(),
        source_digest: bundle.manifest.files[0].content_digest.clone(),
        next_record_ordinal: 3,
        emitted_facts: 1,
        quarantined_rows: 0,
    };

    let resumed = run_provider_conformance(&provider, &bundle, Some(&checkpoint))
        .expect("resumed build conforms");
    assert_eq!(resumed.facts.len(), 2);
    assert_eq!(resumed.facts[0].fact_key, "fact.synthetic:beta:amber");
    assert_eq!(
        resumed
            .checkpoint
            .as_ref()
            .expect("checkpoint")
            .next_record_ordinal,
        5
    );
}

#[test]
fn resource_limits_and_undeclared_file_reads_are_rejected() {
    let provider = FixtureProvider;
    let oversized = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|ok\nr3|fact.synthetic|gamma|clear|ok\nr4|fact.synthetic|delta|green|ok\n",
        "rev-f",
    );
    let error =
        run_provider_conformance(&provider, &oversized, None).expect_err("row limit should fail");
    assert_eq!(error.code, ProviderSdkErrorCode::ResourceLimitExceeded);

    let undeclared_provider = UndeclaredFileProvider;
    let bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\n",
        "rev-g",
    );
    let error = run_provider_conformance(&undeclared_provider, &bundle, None)
        .expect_err("undeclared file usage should fail");
    assert_eq!(error.code, ProviderSdkErrorCode::UndeclaredFile);
}

#[test]
fn source_manifest_version_is_checked_before_materialization_and_direct_finalization() {
    let provider = FixtureProvider;
    let mut bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\n",
        "rev-version",
    );
    let draft = provider.materialize(&bundle, None).unwrap();
    bundle.manifest.manifest_version = "frozen_source_manifest.v2".into();
    let error = run_provider_conformance(&provider, &bundle, None).unwrap_err();
    assert_eq!(error.code, ProviderSdkErrorCode::CompatibilityPolicy);
    let error =
        provider_sdk::finalize_materialization(&provider.manifest(), &bundle, draft).unwrap_err();
    assert_eq!(error.code, ProviderSdkErrorCode::CompatibilityPolicy);
}

#[test]
fn manifest_only_validation_matches_bundle_and_rejects_bad_declarations() {
    let mut bundle = fixture_bundle("records.pipe", "record_id\nr1\n", "rev-manifest");
    let manifest = provider_sdk::finalize_source_manifest(bundle.manifest.clone()).unwrap();
    assert_eq!(
        provider_sdk::finalize_source_bundle(bundle.clone())
            .unwrap()
            .manifest,
        manifest
    );
    bundle.manifest.files[0].content_digest = "blake3:bad".into();
    assert_eq!(
        provider_sdk::finalize_source_manifest(bundle.manifest.clone())
            .unwrap_err()
            .code,
        ProviderSdkErrorCode::ArtifactContract
    );
    bundle.manifest = manifest;
    bundle.manifest.files[0].path = "../records.pipe".into();
    assert_eq!(
        provider_sdk::finalize_source_manifest(bundle.manifest)
            .unwrap_err()
            .code,
        ProviderSdkErrorCode::ArtifactContract
    );
}

#[test]
fn offline_network_attempts_are_rejected() {
    let bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\n",
        "rev-h",
    );
    let error = run_provider_conformance(&NetworkAttemptProvider, &bundle, None)
        .expect_err("offline policy should fail");
    assert_eq!(error.code, ProviderSdkErrorCode::OfflinePolicy);
}

#[test]
fn package_determinism_and_source_revision_semantic_diff_are_stable() {
    let provider = FixtureProvider;
    let left_bundle = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|ok\n",
        "rev-left",
    );
    let right_bundle_same = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|ok\n",
        "rev-left",
    );
    let right_bundle_changed = fixture_bundle(
        "records.pipe",
        "record_id|fact_type|subject|value|status\nr1|fact.synthetic|alpha|north|ok\nr2|fact.synthetic|beta|amber|quarantine\nr3|fact.synthetic|gamma|clear|ok\n",
        "rev-right",
    );

    let left = run_provider_conformance(&provider, &left_bundle, None).expect("left package");
    let same = run_provider_conformance(&provider, &right_bundle_same, None).expect("same package");
    let changed =
        run_provider_conformance(&provider, &right_bundle_changed, None).expect("changed package");

    assert_eq!(canonical_json(&left), canonical_json(&same));

    let diff = semantic_diff(&left, &changed).expect("semantic diff");
    assert!(diff.source_manifest_digest_changed);
    assert_eq!(diff.added_fact_keys, vec!["fact.synthetic:gamma:clear"]);
    assert_eq!(diff.added_quarantine_keys, vec!["row:r2:quarantine_status"]);
}

#[test]
fn source_scan_keeps_real_provider_clients_and_unsafe_execution_out_of_sdk_contract() {
    let lower_source = MODULE_SOURCE.to_ascii_lowercase();
    let lower_schema = SCHEMA_JSON.to_ascii_lowercase();
    for banned in ["openfigi", "sec", "vendor", "agency"] {
        assert!(
            !contains_forbidden_word(&lower_source, banned),
            "provider sdk should not embed concrete provider client term {banned}"
        );
        assert!(
            !contains_forbidden_word(&lower_schema, banned),
            "provider schema should not embed concrete provider client term {banned}"
        );
    }
    for banned in ["std::process::command", "command::new", "spawn(", "reqwest"] {
        assert!(
            !lower_source.contains(banned),
            "provider sdk should not execute or call live network via {banned}"
        );
    }
}

struct FixtureProvider;

impl FrozenSourceProvider for FixtureProvider {
    fn manifest(&self) -> ProviderManifest {
        manifest()
    }

    fn materialize(
        &self,
        bundle: &FrozenSourceBundle,
        checkpoint: Option<&ProviderCheckpoint>,
    ) -> ProviderSdkResult<ProviderMaterializationDraft> {
        let file = &bundle.files[0];
        let source_digest = bundle.manifest.files[0].content_digest.clone();
        let text = std::str::from_utf8(&file.content).expect("fixture source is UTF-8");
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default();

        let mut diagnostics = Vec::new();
        if header != "record_id|fact_type|subject|value|status" {
            diagnostics.push(ProviderDiagnostic {
                severity: ProviderDiagnosticSeverity::Error,
                code: "schema_drift".to_string(),
                message: format!("unexpected header {header}"),
                source_path: Some(file.path.clone()),
                locator: Some(SourceRecordLocator {
                    source_path: file.path.clone(),
                    record_ordinal: 1,
                    line_number: 1,
                    field_path: Some("header".to_string()),
                }),
            });
            return Ok(ProviderMaterializationDraft {
                used_source_paths: vec![file.path.clone()],
                attempted_network_access: false,
                facts: Vec::new(),
                quarantined_rows: Vec::new(),
                diagnostics,
                checkpoint: checkpoint.cloned(),
            });
        }

        let start_record = checkpoint
            .map(|checkpoint| checkpoint.next_record_ordinal)
            .unwrap_or(2);
        let mut facts = Vec::new();
        let mut quarantined_rows = Vec::new();
        let mut last_record_ordinal = start_record.saturating_sub(1);

        for (index, row) in lines.enumerate() {
            let record_ordinal = u64::try_from(index + 2).expect("record ordinal fits u64");
            if record_ordinal < start_record {
                continue;
            }
            last_record_ordinal = record_ordinal;
            let locator = SourceRecordLocator {
                source_path: file.path.clone(),
                record_ordinal,
                line_number: record_ordinal,
                field_path: None,
            };
            let parts = row.split('|').collect::<Vec<_>>();
            if parts.len() != 5 {
                quarantined_rows.push(ProviderQuarantineRow {
                    quarantine_key: format!("row:{record_ordinal}:malformed"),
                    reason_code: "malformed_record".to_string(),
                    raw_record_digest: digest_string(row),
                    source_digest: source_digest.clone(),
                    locator,
                    message: "row must contain five pipe-delimited fields".to_string(),
                });
                continue;
            }

            let [record_id, fact_type, subject, value, status] =
                <[_; 5]>::try_from(parts).expect("parts length checked");
            if status == "quarantine" {
                quarantined_rows.push(ProviderQuarantineRow {
                    quarantine_key: format!("row:{record_id}:quarantine_status"),
                    reason_code: "quarantine_status".to_string(),
                    raw_record_digest: digest_string(row),
                    source_digest: source_digest.clone(),
                    locator,
                    message: "row requested quarantine".to_string(),
                });
                continue;
            }
            if status != "ok" {
                quarantined_rows.push(ProviderQuarantineRow {
                    quarantine_key: format!("row:{record_id}:unknown_status"),
                    reason_code: "unknown_status".to_string(),
                    raw_record_digest: digest_string(row),
                    source_digest: source_digest.clone(),
                    locator,
                    message: format!("unknown status {status}"),
                });
                continue;
            }

            facts.push(ProviderFactRecord {
                fact_key: format!("{fact_type}:{subject}:{value}"),
                fact_schema: "fact.synthetic.v1".to_string(),
                fields: BTreeMap::from([
                    ("fact_type".to_string(), fact_type.to_string()),
                    ("subject".to_string(), subject.to_string()),
                    ("value".to_string(), value.to_string()),
                ]),
                source_digest: source_digest.clone(),
                locator,
            });
        }

        let checkpoint = Some(ProviderCheckpoint {
            source_path: file.path.clone(),
            source_digest,
            next_record_ordinal: last_record_ordinal.saturating_add(1),
            emitted_facts: facts.len(),
            quarantined_rows: quarantined_rows.len(),
        });

        Ok(ProviderMaterializationDraft {
            used_source_paths: vec![file.path.clone()],
            attempted_network_access: false,
            facts,
            quarantined_rows,
            diagnostics,
            checkpoint,
        })
    }
}

struct UndeclaredFileProvider;

impl FrozenSourceProvider for UndeclaredFileProvider {
    fn manifest(&self) -> ProviderManifest {
        manifest()
    }

    fn materialize(
        &self,
        bundle: &FrozenSourceBundle,
        _checkpoint: Option<&ProviderCheckpoint>,
    ) -> ProviderSdkResult<ProviderMaterializationDraft> {
        let file = &bundle.files[0];
        Ok(ProviderMaterializationDraft {
            used_source_paths: vec![file.path.clone(), "extra.pipe".to_string()],
            attempted_network_access: false,
            facts: Vec::new(),
            quarantined_rows: Vec::new(),
            diagnostics: Vec::new(),
            checkpoint: None,
        })
    }
}

struct NetworkAttemptProvider;

impl FrozenSourceProvider for NetworkAttemptProvider {
    fn manifest(&self) -> ProviderManifest {
        manifest()
    }

    fn materialize(
        &self,
        _bundle: &FrozenSourceBundle,
        _checkpoint: Option<&ProviderCheckpoint>,
    ) -> ProviderSdkResult<ProviderMaterializationDraft> {
        Ok(ProviderMaterializationDraft {
            used_source_paths: vec!["records.pipe".to_string()],
            attempted_network_access: true,
            facts: Vec::new(),
            quarantined_rows: Vec::new(),
            diagnostics: Vec::new(),
            checkpoint: None,
        })
    }
}

fn manifest() -> ProviderManifest {
    ProviderManifest {
        schema_version: String::new(),
        provider_id: "pkg.synthetic.provider".to_string(),
        provider_version: "1.2.3".to_string(),
        source_manifest_version: "frozen_source_manifest.v1".to_string(),
        capabilities: vec![
            ProviderCapability::FrozenSourceOnly,
            ProviderCapability::StreamingParser,
            ProviderCapability::CheckpointResume,
            ProviderCapability::QuarantineRows,
            ProviderCapability::SemanticDiff,
        ],
        parser: ProviderParserContract {
            source_format: SourceFormat::DelimitedUtf8,
            streaming: true,
            checkpoint_unit: CheckpointUnit::RecordOrdinal,
            required_fields: vec![
                "record_id".to_string(),
                "fact_type".to_string(),
                "subject".to_string(),
                "value".to_string(),
                "status".to_string(),
            ],
        },
        mapping: ProviderMappingContract {
            fact_schema: "fact.synthetic.v1".to_string(),
            fact_key_description: "fact_type + subject + value".to_string(),
            provenance_locator_kind: "line_number_record_ordinal".to_string(),
            quarantine_reason_codes: vec![
                "malformed_record".to_string(),
                "quarantine_status".to_string(),
                "unknown_status".to_string(),
                "duplicate_fact_key".to_string(),
            ],
        },
        policies: ProviderBuildPolicies {
            acquisition_separate_from_build: true,
            offline_build_only: true,
            undeclared_file_policy: UndeclaredFilePolicy::Reject,
            duplicate_fact_policy: DuplicateFactPolicy::QuarantineLaterDuplicates,
        },
        limits: ProviderBuildLimits {
            max_input_bytes: 1024,
            max_rows: 3,
            max_facts: 16,
            max_quarantine_rows: 16,
            max_diagnostics: 16,
        },
        licenses: ProviderLicenseContract {
            source_license_expression: "CC0-1.0".to_string(),
            output_license_expression: "MIT".to_string(),
            attribution_required: false,
        },
        semantic_diff_dimensions: vec![
            provider_sdk::SemanticDiffDimension::Facts,
            provider_sdk::SemanticDiffDimension::Quarantine,
            provider_sdk::SemanticDiffDimension::Diagnostics,
            provider_sdk::SemanticDiffDimension::SourceRevision,
        ],
    }
}

fn fixture_bundle(path: &str, content: &str, source_revision: &str) -> FrozenSourceBundle {
    FrozenSourceBundle {
        manifest: FrozenSourceManifest {
            manifest_version: "frozen_source_manifest.v1".to_string(),
            source_id: "synthetic_fixture_source".to_string(),
            source_version: "2026.07".to_string(),
            source_revision: source_revision.to_string(),
            files: vec![DeclaredSourceFile {
                path: path.to_string(),
                media_type: "text/plain".to_string(),
                content_digest: digest_bytes(content.as_bytes()),
                bytes: content.len(),
            }],
        },
        files: vec![FrozenSourceFile {
            path: path.to_string(),
            content: content.as_bytes().to_vec(),
        }],
    }
}

fn canonical_json(package: &ProviderMaterializationPackage) -> Vec<u8> {
    serde_json::to_vec(package).expect("package serializes")
}

fn digest_string(value: &str) -> String {
    digest_bytes(value.as_bytes())
}

fn digest_bytes(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

fn contains_forbidden_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|token| token == needle)
}
