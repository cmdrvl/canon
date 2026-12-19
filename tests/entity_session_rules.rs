#![forbid(unsafe_code)]

use assert_cmd::Command;
use canon::entity::session::rules::{
    DEFAULT_MAX_CLUSTER_SURFACES, SESSION_RULES_VERSION, init_rules, parse_rules, validate_rules,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

fn rules_file(temp: &TempDir, contents: &str) -> PathBuf {
    let path = temp.path().join("rules.yaml");
    fs::write(&path, contents).expect("rules fixture");
    path
}

fn canon_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_canon"))
}

fn init_session(temp: &TempDir, label: &str) -> PathBuf {
    let registry = temp.path().join(format!("{label}-registry"));
    let session = temp.path().join(format!("{label}-session"));
    canon_command()
        .args([
            "entity",
            "session",
            "init",
            "--goal",
            "rule table acceptance",
            "--registry",
            registry.to_str().expect("registry path"),
            "--work-dir",
            session.to_str().expect("session path"),
            "--registry-id",
            "organisations",
            "--prefix",
            "ORG",
        ])
        .assert()
        .success();
    session
}

fn write_jsonl(temp: &TempDir, name: &str, rows: &[Value]) -> PathBuf {
    let path = temp.path().join(name);
    let contents = rows
        .iter()
        .map(|row| serde_json::to_string(row).expect("JSON row"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{contents}\n")).expect("JSONL fixture");
    path
}

fn ingest(session: &Path, observations: &Path) {
    canon_command()
        .args([
            "entity",
            "session",
            "ingest",
            session.to_str().expect("session path"),
            observations.to_str().expect("observations path"),
        ])
        .assert()
        .success();
}

fn solve(session: &Path, rules: &Path) -> Value {
    let output = canon_command()
        .args([
            "entity",
            "session",
            "solve",
            session.to_str().expect("session path"),
            "--rules",
            rules.to_str().expect("rules path"),
        ])
        .assert()
        .success();
    serde_json::from_slice(&output.get_output().stdout).expect("solve JSON")
}

fn observation(id: &str, surface: &str, lineage: &str, keys: Value) -> Value {
    json!({
        "obs_id": id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": keys,
        "source": {
            "channel": "fixture",
            "id": "rules-fixture",
            "lineage": lineage
        }
    })
}

fn observation_with_ancestry(
    id: &str,
    surface: &str,
    status: &str,
    origin_source_ids: &[&str],
) -> Value {
    json!({
        "obs_id": id,
        "entity_type": "organisation",
        "surface": surface,
        "source": {
            "channel": "fixture",
            "id": format!("observation-{id}"),
            "ancestry": {
                "status": status,
                "origin_source_ids": origin_source_ids
            }
        }
    })
}

fn pair_evidence_with_ancestry(
    kind: &str,
    left: &str,
    right: &str,
    origin_source_ids: &[&str],
) -> Value {
    json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": {"rule": format!("fixture_{kind}")},
        "source": {
            "channel": "fixture",
            "id": format!("evidence-{kind}-{left}-{right}"),
            "ancestry": {
                "status": "known",
                "origin_source_ids": origin_source_ids
            }
        },
        "asserted_by": "script:rules-fixture"
    })
}

fn pair_evidence(kind: &str, left: &str, right: &str, lineage: &str) -> Value {
    json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": {"rule": format!("fixture_{kind}")},
        "source": {"channel": "fixture", "id": format!("evidence-{lineage}"), "lineage": lineage},
        "asserted_by": "script:rules-fixture"
    })
}

const V1: &str = r#"version: canon.entity.session.rules.v1
keys:
  cik: {authoritative: true, single_valued: true}
  lei: {authoritative: true, single_valued: true}
  ticker: {authoritative: false, single_valued: false}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
  required_evidence_types: []
standalone:
  mint_when_authoritative_key: true
guards:
  max_cluster_surfaces: 50
"#;

#[test]
fn rules_init_template_round_trips_through_validator() {
    let temp = TempDir::new().expect("temp root");
    let path = temp.path().join("generated-rules.yaml");
    canon_command()
        .args([
            "entity",
            "session",
            "rules",
            "init",
            "--out",
            path.to_str().expect("rules path"),
        ])
        .assert()
        .success();
    let output = init_rules(Some(&path)).expect("rules init");
    assert_eq!(output.version, SESSION_RULES_VERSION);
    assert_eq!(output.path.as_deref(), path.to_str());
    let validated = validate_rules(&path).expect("template validates");
    assert_eq!(validated.version, SESSION_RULES_VERSION);
    assert_eq!(validated.max_cluster_surfaces, DEFAULT_MAX_CLUSTER_SURFACES);
    assert_eq!(validated.key_namespaces, vec!["cik", "lei", "ticker"]);
    canon_command()
        .args([
            "entity",
            "session",
            "rules",
            "validate",
            path.to_str().expect("rules path"),
        ])
        .assert()
        .success();
}

#[test]
fn rules_parse_namespace_policies_and_alternatives() {
    let temp = TempDir::new().expect("temp root");
    let path = rules_file(
        &temp,
        &V1.replace(
            "required_evidence_types: []",
            "required_evidence_types: [name_equivalent]\n  any_of:\n    - {required_evidence_types: [same_slot, name_equivalent], min_independent_origins: 1}",
        ),
    );
    let (rules, hash) = parse_rules(&path).expect("rules parse");
    assert!(!hash.is_empty());
    assert!(rules.key_rules["cik"].authoritative);
    assert!(rules.key_rules["cik"].single_valued);
    assert!(!rules.key_rules["ticker"].authoritative);
    assert!(!rules.key_rules["ticker"].single_valued);
    assert_eq!(rules.tier_b_alternatives.len(), 1);
    // Evidence-kind lists are BTreeSet-canonicalized so the rules hash does not
    // depend on the order in which equivalent YAML declarations are written.
    assert_eq!(
        rules.tier_b_alternatives[0].required_evidence_types,
        vec!["name_equivalent", "same_slot"]
    );
    assert_eq!(rules.tier_b_alternatives[0].min_independent_origins, 1);
}

#[test]
fn rules_refusals_name_each_planted_yaml_path_and_values() {
    let cases = [
        ("min_distinct_lineages: 0", "tier_b.min_distinct_lineages"),
        (
            "eligible_evidence_types: [unknown_kind]",
            "tier_b.eligible_evidence_types[0]",
        ),
        ("min_distinct_lineage: 2", "tier_b.min_distinct_lineage"),
    ];
    for (fragment, expected_path) in cases {
        let temp = TempDir::new().expect("temp root");
        let contents = V1.replace("min_distinct_lineages: 2", fragment);
        let path = rules_file(&temp, &contents);
        let refusal = parse_rules(&path).expect_err("invalid rules must refuse");
        assert_eq!(refusal.detail["yaml_path"], expected_path);
        assert!(refusal.detail.get("offending_value").is_some());
        assert!(
            refusal.detail.get("allowed_values").is_some() || expected_path.ends_with("lineage")
        );
    }
}

#[test]
fn legacy_authoritative_key_list_remains_accepted() {
    let temp = TempDir::new().expect("temp root");
    let path = rules_file(
        &temp,
        &V1.replace(
            "cik: {authoritative: true, single_valued: true}\n  lei: {authoritative: true, single_valued: true}\n  ticker: {authoritative: false, single_valued: false}",
            "authoritative: [cik, lei]",
        ),
    );
    let (rules, _) = parse_rules(&path).expect("legacy rule table");
    assert_eq!(rules.authoritative_keys, vec!["cik", "lei"]);
    assert!(rules.key_rules["cik"].single_valued);
}

const PAIRED: &str = r#"version: canon.entity.session.rules.v1
keys:
  serial: {authoritative: true, single_valued: true, unless_shared_key: unit_id}
  unit_id: {authoritative: true, single_valued: false}
  owner: {single_valued: true}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
"#;

#[test]
fn unless_shared_key_validates_the_reference_and_participates_in_the_rules_hash() {
    let temp = TempDir::new().unwrap();
    let path = rules_file(&temp, PAIRED);
    canon_command()
        .args(["session", "rules", "validate"])
        .arg(&path)
        .assert()
        .success();
    let paired = validate_rules(&path).unwrap();
    let ordinary = validate_rules(&rules_file(
        &temp,
        &PAIRED.replace(", unless_shared_key: unit_id", ""),
    ))
    .unwrap();
    assert_ne!(paired.rules_hash, ordinary.rules_hash);
    for (before, after) in [
        ("key: unit_id", "key: unknown"),
        ("key: unit_id", "key: owner"),
        ("key: unit_id", "key: SERIAL"),
        ("key: unit_id", "key: '  '"),
        ("key: unit_id", "key: [unit_id]"),
        ("true, unless", "false, unless"),
    ] {
        let err = validate_rules(&rules_file(&temp, &PAIRED.replace(before, after))).unwrap_err();
        assert_eq!(err.detail["yaml_path"], "keys.serial.unless_shared_key");
    }
}

fn assert_claims(temp: &TempDir, session: &Path, claims: &[Value]) {
    canon_command()
        .args(["session", "assert"])
        .arg(session)
        .arg(write_jsonl(temp, "claims.jsonl", claims))
        .assert()
        .success();
}

fn alias(left: &str, right: &str) -> Value {
    json!({
        "type":"asserted_alias", "left":left, "right":right,
        "basis":{"reason":"claimed alternate spelling"},
        "source":{"channel":"human","id":"reviewer"}, "asserted_by":"human:reviewer"
    })
}

fn commit(session: &Path) -> Value {
    let result = canon_command()
        .args(["session", "commit"])
        .arg(session)
        .args(["--bump", "patch"])
        .assert()
        .success();
    serde_json::from_slice(&result.get_output().stdout).unwrap()
}

#[test]
fn every_carrier_must_supply_the_same_witness_even_inside_one_surface_or_across_a_bridge() {
    let temp = TempDir::new().unwrap();
    let rules = rules_file(&temp, PAIRED);
    for (label, left, right, extra, bridge) in [
        (
            "missing",
            json!({"serial":"S1"}),
            json!({"serial":"S2"}),
            None,
            false,
        ),
        (
            "empty",
            json!({"serial":"S1", "unit_id":" "}),
            json!({"serial":"S2","unit_id":"U"}),
            None,
            false,
        ),
        (
            "different",
            json!({"serial":"S1","unit_id":"U"}),
            json!({"serial":"S2","unit_id":"V"}),
            None,
            false,
        ),
        (
            "bridge",
            json!({"serial":"S1"}),
            json!({"serial":"S2"}),
            Some(("Middle", json!({"unit_id":"U"}))),
            true,
        ),
        (
            "pooled",
            json!({"serial":"S1"}),
            json!({"serial":"S2","unit_id":"U"}),
            Some(("Left", json!({"unit_id":"U"}))),
            false,
        ),
        (
            "third",
            json!({"serial":"S1","unit_id":"U"}),
            json!({"serial":"S2","unit_id":"U"}),
            Some(("Middle", json!({"serial":"S3"}))),
            true,
        ),
        (
            "other",
            json!({"serial":"S1","unit_id":"U","owner":"X"}),
            json!({"serial":"S2","unit_id":"U","owner":"Y"}),
            None,
            false,
        ),
    ] {
        let session = init_session(&temp, label);
        let mut rows = vec![
            observation("a", "Left", "1", left),
            observation("b", "Right", "2", right),
        ];
        if let Some((name, keys)) = extra {
            rows.push(observation("c", name, "3", keys));
        }
        ingest(&session, &write_jsonl(&temp, "observations.jsonl", &rows));
        if bridge {
            assert_claims(&temp, &session, &[alias("a", "c"), alias("c", "b")]);
        } else {
            assert_claims(&temp, &session, &[alias("a", "b")]);
        }
        let result = solve(&session, &rules);
        assert_eq!(result["summary"]["contradiction"], 1, "{label}: {result}");
        assert_eq!(
            result["clusters"][0]["reason"], "key_conflict",
            "{label}: {result}"
        );
        assert_eq!(result["clusters"][0]["observation_count"], rows.len());
        assert_eq!(result["summary"]["accepted_tier_a"], 0);
    }
}

#[test]
fn a_witness_only_waives_one_conflict_and_cannot_cancel_distinct() {
    let temp = TempDir::new().unwrap();
    let rules = rules_file(&temp, PAIRED);
    let session = init_session(&temp, "veto");
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "rows.jsonl",
            &[
                observation("a", "Left", "1", json!({"serial":"S1","unit_id":"U"})),
                observation("b", "Right", "2", json!({"serial":"S2","unit_id":"U"})),
            ],
        ),
    );
    assert_claims(
        &temp,
        &session,
        &[json!({
            "type":"distinct", "left":"a","right":"b",
            "basis":{"authority":"authoritative_incompatibility"},
            "source":{"channel":"human","id":"reviewer"},"asserted_by":"human:reviewer"
        })],
    );
    let result = solve(&session, &rules);
    assert_eq!(result["clusters"][0]["reason"], "distinct", "{result}");
    assert_eq!(result["clusters"][0]["outcome"], "contradiction");
}

fn next_session(temp: &TempDir, registry: &Path, name: &str, row: Value) -> PathBuf {
    let session = temp.path().join(name);
    canon_command()
        .args(["session", "init", "--goal", "attach", "--registry"])
        .arg(registry)
        .arg("--work-dir")
        .arg(&session)
        .assert()
        .success();
    ingest(&session, &write_jsonl(temp, "next.jsonl", &[row]));
    session
}

#[test]
fn paired_keys_commit_replay_and_attach_with_proof_across_sessions() {
    let temp = TempDir::new().unwrap();
    let rules = rules_file(&temp, PAIRED);
    let session = init_session(&temp, "devices");
    let registry = temp.path().join("devices-registry");
    let mut rows = vec![
        observation("a", "Left", "1", json!({"serial":"S1","unit_id":"U"})),
        observation("b", "Right", "2", json!({"serial":"S2","unit_id":"U"})),
    ];
    ingest(&session, &write_jsonl(&temp, "rows.jsonl", &rows));
    let first = solve(&session, &rules);
    assert_eq!(first["summary"]["accepted_tier_a"], 1, "{first}");
    assert_eq!(first["clusters"][0]["keys"]["serial"], json!(["S1", "S2"]));
    rows.reverse();
    let reverse = init_session(&temp, "reverse");
    ingest(&reverse, &write_jsonl(&temp, "reverse.jsonl", &rows));
    let reversed = solve(&reverse, &rules);
    assert_eq!(first["clusters"], reversed["clusters"]);
    assert_eq!(first["key_pairings"], reversed["key_pairings"]);
    let receipt = commit(&session);
    let id = receipt["minted"][0]["canonical_id"].as_str().unwrap();
    let third = next_session(
        &temp,
        &registry,
        "third",
        observation(
            "c",
            "New spelling",
            "3",
            json!({"serial":"S3","unit_id":"U"}),
        ),
    );
    let solved = solve(&third, &rules);
    assert!(
        solved["clusters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["incumbent_canonical_id"] == id && c["outcome"] == "accepted"),
        "{solved}"
    );
    commit(&third);
    let tape = temp.path().join("tape.csv");
    fs::write(&tape, "key\nS1\nS2\nS3\nU\n").unwrap();
    let output = canon_command()
        .arg(tape)
        .arg("--registry")
        .arg(&registry)
        .args(["--column", "key", "--explicit", "--plain-json-values"])
        .assert()
        .success();
    let replay: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let mappings = replay["mappings"].as_array().unwrap();
    assert_eq!(mappings.len(), 4);
    assert!(mappings.iter().all(|row| row["canonical_id"] == id));
    for (name, unit, expected) in [
        ("matched", "U", "accepted"),
        ("mismatch", "V", "contradiction"),
    ] {
        let next = next_session(
            &temp,
            &registry,
            name,
            observation("d", "Left", "4", json!({"serial":"S4","unit_id":unit})),
        );
        let result = solve(&next, &rules);
        let cluster = result["clusters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["surfaces"].as_array().unwrap().contains(&json!("Left")))
            .unwrap();
        assert_eq!(cluster["outcome"], expected, "{result}");
    }
    // An exact serial alone cannot justify joining its other incumbent serials.
    let missing = next_session(
        &temp,
        &registry,
        "missing",
        observation("e", "Left", "5", json!({"serial":"S1"})),
    );
    let result = solve(&missing, &rules);
    assert_eq!(result["contradictions"][0]["reason"], "key_conflict");
}

#[test]
fn newly_shared_key_cannot_unify_distinct_incumbent_ids() {
    let temp = TempDir::new().unwrap();
    let rules = rules_file(&temp, PAIRED);
    let session = init_session(&temp, "separate");
    let registry = temp.path().join("separate-registry");
    let rows = [
        observation("a", "Left", "1", json!({"serial":"S1","unit_id":"U1"})),
        observation("b", "Right", "2", json!({"serial":"S2","unit_id":"U2"})),
    ];
    ingest(&session, &write_jsonl(&temp, "rows.jsonl", &rows));
    solve(&session, &rules);
    let receipt = commit(&session);
    assert_eq!(receipt["minted"].as_array().unwrap().len(), 2);
    let next = next_session(
        &temp,
        &registry,
        "joined",
        observation("c", "Left", "3", json!({"serial":"S1","unit_id":"U"})),
    );
    let right = observation("d", "Right", "4", json!({"serial":"S2","unit_id":"U"}));
    ingest(&next, &write_jsonl(&temp, "right.jsonl", &[right]));
    let result = solve(&next, &rules);
    assert_eq!(
        result["contradictions"][0]["reason"], "incumbent_conflict",
        "{result}"
    );
    assert_eq!(result["summary"]["accepted_tier_a"], 0);
}

#[test]
fn flat_incumbent_aliases_cannot_prove_a_key_pair_even_via_a_registry_endpoint() {
    let temp = TempDir::new().unwrap();
    let legacy = rules_file(&temp, &PAIRED.replace(", unless_shared_key: unit_id", ""));
    let session = init_session(&temp, "legacy");
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "old.jsonl",
            &[observation(
                "a",
                "Old name",
                "1",
                json!({"serial":"S1","unit_id":"U"}),
            )],
        ),
    );
    let result = solve(&session, &legacy);
    assert!(result.get("key_pairings").is_none());
    assert_eq!(commit(&session)["minted"].as_array().unwrap().len(), 1);
    let rules = rules_file(&temp, PAIRED);
    for name in ["Old name", "New name"] {
        let next = next_session(
            &temp,
            &temp.path().join("legacy-registry"),
            name,
            observation("b", name, "2", json!({"serial":"S2","unit_id":"U"})),
        );
        let result = solve(&next, &rules);
        assert_eq!(
            result["contradictions"][0]["reason"], "key_conflict",
            "{result}"
        );
    }
}

#[test]
fn known_empty_ancestry_is_rejected_during_observation_ingest() {
    let temp = TempDir::new().expect("temp root");
    let registry = temp.path().join("registry");
    let session = temp.path().join("session");
    canon_command()
        .args([
            "entity",
            "session",
            "init",
            "--goal",
            "ancestry validation",
            "--registry",
            registry.to_str().expect("registry path"),
            "--work-dir",
            session.to_str().expect("session path"),
            "--registry-id",
            "organisations",
            "--prefix",
            "ORG",
        ])
        .assert()
        .success();
    let observations = temp.path().join("observations.jsonl");
    fs::write(
        &observations,
        r#"{"obs_id":"bad-ancestry","entity_type":"organisation","surface":"Solo Corp","source":{"channel":"fixture","ancestry":{"status":"known","origin_source_ids":[]}}}
"#,
    )
    .expect("observations");
    let output = canon_command()
        .args([
            "entity",
            "session",
            "ingest",
            session.to_str().expect("session path"),
            observations.to_str().expect("observations path"),
        ])
        .assert()
        .code(1);
    let payload: Value = serde_json::from_slice(&output.get_output().stdout).expect("JSON output");
    assert_eq!(
        payload["rejected"][0]["code"],
        "missing_field:source.ancestry.origin_source_ids"
    );
}

#[test]
fn v1_rules_accept_a_lone_authoritative_key_but_review_a_ticker_only_pair() {
    let temp = TempDir::new().expect("temp root");
    let rules = rules_file(&temp, V1);
    let session = init_session(&temp, "key-and-ticker");
    let observations = write_jsonl(
        &temp,
        "key-and-ticker.jsonl",
        &[
            observation("solo", "Solo Corp", "origin-solo", json!({"cik": "555"})),
            observation("ticker-a", "Ticker A", "origin-a", json!({"ticker": "ABC"})),
            observation("ticker-b", "Ticker B", "origin-b", json!({"ticker": "ABC"})),
        ],
    );
    ingest(&session, &observations);
    let payload = solve(&session, &rules);
    let clusters = payload["clusters"].as_array().expect("clusters");
    let solo = clusters
        .iter()
        .find(|cluster| cluster["surfaces"] == json!(["Solo Corp"]))
        .expect("solo cluster");
    assert_eq!(solo["outcome"], "accepted");
    assert_eq!(solo["reason"], "single_keyed");
    assert_eq!(solo["tier"], "A");
    assert_eq!(payload["summary"]["review"], 1);
    assert_eq!(payload["summary"]["accepted_tier_a"], 1);
}

#[test]
fn required_evidence_type_keeps_otherwise_diverse_pair_in_review() {
    let temp = TempDir::new().expect("temp root");
    let rules = rules_file(
        &temp,
        &V1.replace(
            "required_evidence_types: []",
            "required_evidence_types: [name_equivalent]",
        ),
    );
    let session = init_session(&temp, "required-kind");
    let observations = write_jsonl(
        &temp,
        "required-kind-observations.jsonl",
        &[
            observation("left", "Left Corp", "origin-left", json!({})),
            observation("right", "Right Corp", "origin-right", json!({})),
        ],
    );
    ingest(&session, &observations);
    let evidence = write_jsonl(
        &temp,
        "required-kind-evidence.jsonl",
        &[
            pair_evidence("same_slot", "left", "right", "origin-left"),
            pair_evidence("attribute_agreement", "left", "right", "origin-right"),
        ],
    );
    canon_command()
        .args([
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            evidence.to_str().expect("evidence path"),
        ])
        .assert()
        .success();
    let payload = solve(&session, &rules);
    assert_eq!(payload["summary"]["accepted_tier_b"], 0);
    assert_eq!(payload["summary"]["review"], 1);
    assert_eq!(payload["review"][0]["missing"], "required_evidence_type");
}

#[test]
fn ancestry_origin_components_do_not_overcount_one_deal() {
    let temp = TempDir::new().expect("temp root");
    let rules = rules_file(&temp, V1);
    let session = init_session(&temp, "origin-components");
    let observations = write_jsonl(
        &temp,
        "origin-components-observations.jsonl",
        &[
            observation_with_ancestry("same-left", "Same Left", "known", &["deal:D1", "filing:F1"]),
            observation_with_ancestry(
                "same-right",
                "Same Right",
                "known",
                &["deal:D1", "filing:F2"],
            ),
            observation_with_ancestry("diff-left", "Diff Left", "known", &["deal:D2", "filing:F3"]),
            observation_with_ancestry(
                "diff-right",
                "Diff Right",
                "known",
                &["deal:D3", "filing:F4"],
            ),
        ],
    );
    ingest(&session, &observations);
    let evidence = write_jsonl(
        &temp,
        "origin-components-evidence.jsonl",
        &[
            pair_evidence_with_ancestry(
                "same_slot",
                "same-left",
                "same-right",
                &["deal:D1", "filing:F1"],
            ),
            pair_evidence_with_ancestry(
                "name_equivalent",
                "same-left",
                "same-right",
                &["deal:D1", "filing:F2"],
            ),
            pair_evidence_with_ancestry(
                "same_slot",
                "diff-left",
                "diff-right",
                &["deal:D2", "filing:F3"],
            ),
            pair_evidence_with_ancestry(
                "name_equivalent",
                "diff-left",
                "diff-right",
                &["deal:D3", "filing:F4"],
            ),
        ],
    );
    canon_command()
        .args([
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            evidence.to_str().expect("evidence path"),
        ])
        .assert()
        .success();
    let payload = solve(&session, &rules);
    assert_eq!(payload["summary"]["accepted_tier_b"], 1);
    assert_eq!(payload["summary"]["review"], 1);
}

#[test]
fn v1_size_guard_reports_an_oversized_chain_without_accepting_it() {
    let temp = TempDir::new().expect("temp root");
    let rules = rules_file(&temp, V1);
    let session = init_session(&temp, "oversized");
    let observations = (0..60)
        .map(|index| {
            observation(
                &format!("obs-{index:02}"),
                &format!("Surface {index:02}"),
                if index % 2 == 0 {
                    "origin-a"
                } else {
                    "origin-b"
                },
                json!({}),
            )
        })
        .collect::<Vec<_>>();
    let observation_path = write_jsonl(&temp, "oversized-observations.jsonl", &observations);
    ingest(&session, &observation_path);
    let mut evidence = Vec::new();
    for index in 0..59 {
        evidence.push(pair_evidence(
            "same_slot",
            &format!("obs-{index:02}"),
            &format!("obs-{:02}", index + 1),
            "edge-slot",
        ));
        evidence.push(pair_evidence(
            "name_equivalent",
            &format!("obs-{index:02}"),
            &format!("obs-{:02}", index + 1),
            "edge-name",
        ));
    }
    let evidence_path = write_jsonl(&temp, "oversized-evidence.jsonl", &evidence);
    canon_command()
        .args([
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            evidence_path.to_str().expect("evidence path"),
        ])
        .assert()
        .success();
    let payload = solve(&session, &rules);
    assert_eq!(payload["summary"]["oversized_cluster"], 1);
    assert_eq!(payload["summary"]["accepted_tier_b"], 0);
    assert_eq!(payload["clusters"][0]["outcome"], "oversized_cluster");
    assert_eq!(
        payload["clusters"][0]["surfaces"]
            .as_array()
            .expect("oversized cluster surfaces")
            .len(),
        60
    );
}
