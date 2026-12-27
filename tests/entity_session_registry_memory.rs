use assert_cmd::Command;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const RULES: &str = r#"version: canon.entity.session.rules.v1
keys:
  authoritative: [cik]
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
"#;

fn canon() -> Command {
    Command::new(env!("CARGO_BIN_EXE_canon"))
}

fn write_file(temp: &TempDir, name: &str, contents: &str) -> PathBuf {
    let path = temp.path().join(name);
    fs::write(&path, contents).expect("fixture");
    path
}

fn observation(obs_id: &str, lineage: &str, surface: &str) -> String {
    serde_json::to_string(&json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": {"cik": null},
        "source": {"channel": "file", "id": "memory-fixture", "lineage": lineage}
    }))
    .expect("observation JSON")
}

fn same_slot(left: &str, right: &str) -> String {
    serde_json::to_string(&json!({
        "type": "same_slot",
        "left": left,
        "right": right,
        "basis": {
            "rule": "same loan and role",
            "left_value": "loan-7:sponsor",
            "right_value": "loan-7:sponsor",
            "steps": ["join:loan_id", "join:role"]
        },
        "source": {"channel": "agent", "id": "memory-fixture", "lineage": "agent-lineage"},
        "asserted_by": "agent:memory-fixture"
    }))
    .expect("same-slot JSON")
}

fn distinct(left: &str, right: &str) -> String {
    serde_json::to_string(&json!({
        "type": "distinct",
        "left": left,
        "right": right,
        "basis": {"authority": "reviewed"},
        "source": {"channel": "agent", "id": "memory-review", "lineage": "review-lineage"},
        "asserted_by": "human:reviewer"
    }))
    .expect("distinct JSON")
}

fn init(registry: &Path, session: &Path) {
    canon()
        .args([
            "entity",
            "session",
            "init",
            "--goal",
            "registry memory acceptance",
            "--registry",
            registry.to_str().expect("registry path"),
            "--work-dir",
            session.to_str().expect("session path"),
            "--registry-id",
            "organisations",
            "--prefix",
            "ORG",
            "--zero-pad",
            "3",
        ])
        .assert()
        .success();
}

fn run_session(session: &Path, observations: &Path, evidence: &Path, rules: &Path) -> Value {
    canon()
        .args([
            "entity",
            "session",
            "ingest",
            session.to_str().expect("session path"),
            observations.to_str().expect("observations path"),
        ])
        .assert()
        .success();
    canon()
        .args([
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            evidence.to_str().expect("evidence path"),
        ])
        .assert()
        .success();
    canon()
        .args([
            "entity",
            "session",
            "solve",
            session.to_str().expect("session path"),
            "--rules",
            rules.to_str().expect("rules path"),
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .as_slice()
        .pipe(|bytes| serde_json::from_slice(bytes).expect("solve JSON"))
}

trait Pipe: Sized {
    fn pipe<T>(self, function: impl FnOnce(Self) -> T) -> T {
        function(self)
    }
}

impl<T> Pipe for T {}

#[test]
fn registry_memory_persists_known_review_then_vetoes_a_later_merge() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");
    let first_session = temp.path().join("first-session");
    let second_session = temp.path().join("second-session");
    let third_session = temp.path().join("third-session");
    init(&registry, &first_session);

    let first_observations = write_file(
        &temp,
        "first-observations.jsonl",
        &format!(
            "{}\n{}\n",
            observation("alpha-1", "source-a", "Alpha Holdings"),
            observation("beta-1", "source-b", "Beta Holdings")
        ),
    );
    let first_evidence = write_file(
        &temp,
        "first-evidence.jsonl",
        &format!("{}\n", same_slot("alpha-1", "beta-1")),
    );
    let rules = write_file(&temp, "rules.yaml", RULES);
    let first_solve = run_session(&first_session, &first_observations, &first_evidence, &rules);
    assert_eq!(first_solve["summary"]["review_new"], 1);
    assert_eq!(first_solve["summary"]["review_known"], 0);

    let first_commit: Value = canon()
        .args([
            "entity",
            "session",
            "commit",
            first_session.to_str().expect("session path"),
            "--next-version",
            "0.1.0",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .as_slice()
        .pipe(|bytes| serde_json::from_slice(bytes).expect("commit JSON"));
    assert_eq!(first_commit["pending_written"], 1);
    assert!(registry.join("_escrow/pending.jsonl").is_file());

    init(&registry, &second_session);
    let second_observations = write_file(
        &temp,
        "second-observations.jsonl",
        &format!(
            "{}\n{}\n",
            observation("alpha-2", "source-c", "Alpha Holdings"),
            observation("beta-2", "source-d", "Beta Holdings")
        ),
    );
    let second_evidence = write_file(
        &temp,
        "second-evidence.jsonl",
        &format!("{}\n", same_slot("alpha-2", "beta-2")),
    );
    let second_solve = run_session(
        &second_session,
        &second_observations,
        &second_evidence,
        &rules,
    );
    assert_eq!(second_solve["summary"]["review_new"], 0);
    assert_eq!(second_solve["summary"]["review_known"], 1);
    assert!(
        second_solve["review"][0]["known_pending"]
            .as_bool()
            .is_some_and(|value| value)
    );
    assert!(second_solve["review"][0]["escrow_id"].as_str().is_some());

    let veto_session = third_session;
    init(&registry, &veto_session);
    let veto_observations = write_file(
        &temp,
        "veto-observations.jsonl",
        &format!(
            "{}\n{}\n",
            observation("alpha-3", "source-e", "Alpha Holdings"),
            observation("beta-3", "source-f", "Beta Holdings")
        ),
    );
    let veto_evidence = write_file(
        &temp,
        "veto-evidence.jsonl",
        &format!("{}\n", distinct("alpha-3", "beta-3")),
    );
    let veto_solve = run_session(&veto_session, &veto_observations, &veto_evidence, &rules);
    assert_eq!(veto_solve["summary"]["review"], 0);
    let veto_commit: Value = canon()
        .args([
            "entity",
            "session",
            "commit",
            veto_session.to_str().expect("session path"),
            "--next-version",
            "0.2.0",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .as_slice()
        .pipe(|bytes| serde_json::from_slice(bytes).expect("veto commit JSON"));
    assert_eq!(veto_commit["cannot_link_written"], 1);
    assert!(registry.join("_escrow/cannot_link.jsonl").is_file());
    let lint: Value = canon()
        .args([
            "registry",
            "lint",
            registry.to_str().expect("registry path"),
            "--emit",
            "json",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .as_slice()
        .pipe(|bytes| serde_json::from_slice(bytes).expect("lint JSON"));
    assert_eq!(lint["summary"]["errors"], 0);

    let blocked_session = temp.path().join("blocked-session");
    init(&registry, &blocked_session);
    let blocked_observations = write_file(
        &temp,
        "blocked-observations.jsonl",
        &format!(
            "{}\n{}\n",
            observation("alpha-4", "source-g", "Alpha Holdings"),
            observation("beta-4", "source-h", "Beta Holdings")
        ),
    );
    let blocked_evidence = write_file(
        &temp,
        "blocked-evidence.jsonl",
        &format!("{}\n", same_slot("alpha-4", "beta-4")),
    );
    let blocked_solve = run_session(
        &blocked_session,
        &blocked_observations,
        &blocked_evidence,
        &rules,
    );
    assert_eq!(blocked_solve["summary"]["review"], 0);
    assert!(
        blocked_solve["clusters"]
            .as_array()
            .is_some_and(|clusters| {
                clusters.iter().any(|cluster| {
                    cluster["outcome"] == "contradiction"
                        && cluster["reason"] == "registry_cannot_link"
                })
            })
    );
}

const SPLIT_RULES: &str = r#"version: canon.entity.session.rules.v1
keys:
  authoritative: [cik, house_id]
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
"#;

/// A row carrying the key every test shares, and optionally one of its own.
fn keyed(obs_id: &str, surface: &str, house_id: Option<&str>) -> String {
    serde_json::to_string(&json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": {"cik": "111", "house_id": house_id},
        "source": {"channel": "file", "id": "split-fixture", "lineage": obs_id}
    }))
    .expect("observation JSON")
}

fn assertion(kind: &str, left: &str, right: &str, authority: Option<&str>) -> String {
    let basis = match authority {
        Some(authority) => json!({"authority": authority}),
        None => json!({"reason": "unreviewed"}),
    };
    serde_json::to_string(&json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": basis,
        "source": {"channel": "human", "id": "split-review", "locator": "row:1",
                   "content_hash": format!("blake3:{}", "a".repeat(64))},
        "asserted_by": "human:reviewer"
    }))
    .expect("assertion JSON")
}

fn veto(left: &str, right: &str) -> String {
    assertion(
        "distinct",
        left,
        right,
        Some("authoritative_incompatibility"),
    )
}

fn reviewed(left: &str, right: &str) -> String {
    assertion("distinct", left, right, Some("reviewed"))
}

fn alias(left: &str, right: &str) -> String {
    assertion("asserted_alias", left, right, Some("reviewed"))
}

fn lines(rows: &[String]) -> String {
    format!("{}\n", rows.join("\n"))
}

/// Init a session on `registry`, ingest, assert and solve.
fn solved(
    temp: &TempDir,
    registry: &Path,
    name: &str,
    observations: &[String],
    evidence: &[String],
) -> (PathBuf, Value) {
    let session = temp.path().join(name);
    init(registry, &session);
    let observations = write_file(temp, &format!("{name}-obs.jsonl"), &lines(observations));
    let rules = write_file(temp, "split-rules.yaml", SPLIT_RULES);
    let solve = if evidence.is_empty() {
        session_json(&[
            "ingest",
            session.to_str().unwrap(),
            observations.to_str().unwrap(),
        ]);
        session_json(&[
            "solve",
            session.to_str().unwrap(),
            "--rules",
            rules.to_str().unwrap(),
        ])
    } else {
        let evidence = write_file(temp, &format!("{name}-ev.jsonl"), &lines(evidence));
        run_session(&session, &observations, &evidence, &rules)
    };
    (session, solve)
}

fn session_json(args: &[&str]) -> Value {
    let output = canon()
        .args(["entity", "session"])
        .args(args)
        .assert()
        .success();
    serde_json::from_slice(&output.get_output().stdout).expect("session JSON")
}

/// Commit exits 1 when there is nothing to write.
fn commit(session: &Path, version: &str) -> Value {
    let output = canon()
        .args(["entity", "session", "commit", session.to_str().unwrap()])
        .args(["--next-version", version])
        .output()
        .expect("commit");
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    serde_json::from_slice(&output.stdout).expect("commit JSON")
}

/// The exact lookup a consumer runs: value to canonical id, when it resolves.
fn lookup(temp: &TempDir, registry: &Path, value: &str) -> Option<String> {
    let input = write_file(temp, "lookup.csv", &format!("k\n{value}\n"));
    let output = canon()
        .args([
            input.to_str().unwrap(),
            "--registry",
            registry.to_str().unwrap(),
            "--column",
            "k",
            "--no-witness",
            "--explicit",
            "--plain-json-values",
        ])
        .output()
        .expect("lookup");
    let result: Value = serde_json::from_slice(&output.stdout).expect("lookup JSON");
    result["mappings"][0]["canonical_id"]
        .as_str()
        .map(str::to_string)
}

fn cluster_sets(solve: &Value) -> Vec<(Vec<String>, String, String)> {
    let mut clusters = solve["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cluster| {
            let mut surfaces = cluster["surfaces"]
                .as_array()
                .unwrap()
                .iter()
                .map(|surface| surface.as_str().unwrap().to_string())
                .collect::<Vec<_>>();
            surfaces.sort();
            (
                surfaces,
                cluster["outcome"].as_str().unwrap().to_string(),
                cluster["reason"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    clusters.sort();
    clusters
}

fn pair() -> [String; 2] {
    [
        keyed("a", "Alpha Fund", Some("H-A")),
        keyed("b", "Beta Fund", Some("H-B")),
    ]
}

#[test]
fn a_reviewed_distinct_splits_a_shared_key_pair_and_the_key_resolves_to_neither() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");

    // Without the review: the derived veto and the shared key contradict.
    let (session, before) = solved(&temp, &registry, "first", &pair(), &[veto("a", "b")]);
    assert_eq!(before["summary"]["contradiction"], 1);
    assert!(before.get("ambiguous_keys").is_none());
    let frontier = session_json(&["frontier", session.to_str().unwrap(), "--emit", "json"]);
    assert!(
        frontier["work_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["missing"] == "needs_human"),
        "{frontier}"
    );

    let review = write_file(&temp, "review.jsonl", &lines(&[reviewed("a", "b")]));
    session_json(&[
        "assert",
        session.to_str().unwrap(),
        review.to_str().unwrap(),
    ]);
    let rules = temp.path().join("split-rules.yaml");
    let after = session_json(&[
        "solve",
        session.to_str().unwrap(),
        "--rules",
        rules.to_str().unwrap(),
    ]);
    assert_eq!(after["summary"]["contradiction"], 0);
    assert_eq!(after["contradictions"], json!([]));
    assert_eq!(
        cluster_sets(&after),
        [
            (
                vec!["Alpha Fund".into()],
                "accepted".into(),
                "single_keyed".into()
            ),
            (
                vec!["Beta Fund".into()],
                "accepted".into(),
                "single_keyed".into()
            ),
        ]
    );
    for cluster in after["clusters"].as_array().unwrap() {
        assert!(cluster["keys"].get("cik").is_none(), "{cluster}");
    }
    let ambiguous = &after["ambiguous_keys"][0];
    assert_eq!(ambiguous["namespace"], "cik");
    assert_eq!(ambiguous["value"], "111");
    assert_eq!(ambiguous["surfaces"], json!(["Alpha Fund", "Beta Fund"]));
    assert_eq!(ambiguous["decided_by"], json!(["human:reviewer"]));
    let frontier = session_json(&["frontier", session.to_str().unwrap(), "--emit", "json"]);
    for item in frontier["work_items"].as_array().unwrap() {
        assert_ne!(item["missing"], "needs_human", "{frontier}");
        assert_ne!(item["needed_evidence_kinds"], json!(["cik"]), "{frontier}");
    }
    assert!(
        frontier["unresolved_keys"]
            .as_array()
            .unwrap()
            .iter()
            .all(|key| key["namespace"] != "cik"),
        "the settled key is not offered for more evidence: {frontier}"
    );
    let explain = session_json(&["explain", session.to_str().unwrap(), "a", "--emit", "json"]);
    assert!(
        explain
            .to_string()
            .contains("reviewed_distinct: shared key cik:111 is ambiguous"),
        "{explain}"
    );

    let committed = commit(&session, "0.1.0");
    assert_eq!(committed["minted"].as_array().unwrap().len(), 2);
    assert_eq!(committed["cannot_link_written"], 1);
    let alpha = lookup(&temp, &registry, "Alpha Fund").expect("Alpha is committed");
    let beta = lookup(&temp, &registry, "Beta Fund").expect("Beta is committed");
    assert_ne!(alpha, beta);
    assert_eq!(lookup(&temp, &registry, "111"), None);
    assert!(!registry.join("keys.cik.json").exists());
    let memory = fs::read_to_string(registry.join("_escrow/cannot_link.jsonl")).unwrap();
    let fact: Value = serde_json::from_str(memory.trim()).expect("one fact");
    // Each side is named by a key of its own, never by the shared one.
    assert_eq!(fact["left_key"], "house_id:H-A");
    assert_eq!(fact["right_key"], "house_id:H-B");
    assert_eq!(fact["ambiguous_keys"], json!(["cik:111"]));
    assert_eq!(fact["decided_by"], json!(["human:reviewer"]));
    let lint = canon()
        .args([
            "registry",
            "lint",
            registry.to_str().unwrap(),
            "--emit",
            "json",
        ])
        .assert()
        .success();
    let lint: Value = serde_json::from_slice(&lint.get_output().stdout).unwrap();
    assert_eq!(lint["summary"]["errors"], 0);

    // A later session, with no evidence restated: the shared value neither
    // joins a new spelling to a side nor gets written.
    let (later, solve) = solved(
        &temp,
        &registry,
        "later",
        &[
            keyed("a2", "Alpha Fund", None),
            keyed("b2", "Beta Fund", None),
            keyed("c2", "Gamma Fund", None),
        ],
        &[],
    );
    assert_eq!(solve["summary"]["contradiction"], 0);
    assert_eq!(solve["ambiguous_keys"][0]["value"], "111");
    assert_eq!(cluster_sets(&solve).len(), 3, "{solve}");
    let second = commit(&later, "0.2.0");
    assert_eq!(second["minted"], json!([]));
    assert_eq!(lookup(&temp, &registry, "111"), None);
    assert_eq!(lookup(&temp, &registry, "Gamma Fund"), None);
}

#[test]
fn what_a_review_does_not_determine_stays_a_contradiction() {
    let temp = TempDir::new().expect("tempdir");
    let three = [
        keyed("a", "Alpha Fund", Some("H-A")),
        keyed("b", "Beta Fund", Some("H-B")),
        keyed("c", "Gamma Fund", None),
    ];
    let cases: [(&str, &[String], Vec<String>); 5] = [
        ("unreviewed", &three[..2], vec![veto("a", "b")]),
        (
            "disagreeing",
            &three[..2],
            vec![reviewed("a", "b"), alias("a", "b")],
        ),
        ("third-unplaced", &three, vec![reviewed("a", "b")]),
        (
            "third-half-placed",
            &three,
            vec![reviewed("a", "b"), reviewed("c", "b")],
        ),
        (
            "alias-against-veto",
            &three,
            vec![reviewed("a", "b"), alias("c", "a"), veto("c", "a")],
        ),
    ];
    for (name, observations, evidence) in cases {
        let registry = temp.path().join(format!("{name}-registry"));
        let (session, solve) = solved(&temp, &registry, name, observations, &evidence);
        assert_eq!(solve["summary"]["contradiction"], 1, "{name}: {solve}");
        assert!(solve.get("ambiguous_keys").is_none(), "{name}");
        assert_eq!(cluster_sets(&solve).len(), 1, "{name}");
        assert_eq!(commit(&session, "0.1.0")["minted"], json!([]), "{name}");
    }
}

#[test]
fn a_third_member_follows_the_reviews_that_place_it() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");
    let three = [
        keyed("a", "Alpha Fund", Some("H-A")),
        keyed("b", "Beta Fund", Some("H-B")),
        keyed("c", "Gamma Fund", None),
    ];

    // Placed with Alpha by a reviewed alias.
    let (session, solve) = solved(
        &temp,
        &registry,
        "alias",
        &three,
        &[reviewed("a", "b"), alias("c", "a")],
    );
    assert_eq!(
        cluster_sets(&solve),
        [
            (
                vec!["Alpha Fund".into(), "Gamma Fund".into()],
                "accepted".into(),
                "tier_a".into()
            ),
            (
                vec!["Beta Fund".into()],
                "accepted".into(),
                "single_keyed".into()
            ),
        ]
    );
    commit(&session, "0.1.0");
    assert_eq!(
        lookup(&temp, &registry, "Gamma Fund"),
        lookup(&temp, &registry, "Alpha Fund")
    );
    assert!(lookup(&temp, &registry, "Gamma Fund").is_some());
    assert_eq!(lookup(&temp, &registry, "111"), None);

    // Reviewed distinct from both: an entity of its own, with no key left.
    let other = temp.path().join("three-registry");
    let (_, solve) = solved(
        &temp,
        &other,
        "three",
        &three,
        &[reviewed("a", "b"), reviewed("a", "c"), reviewed("b", "c")],
    );
    assert_eq!(solve["summary"]["contradiction"], 0);
    assert_eq!(cluster_sets(&solve).len(), 3);
    assert_eq!(
        cluster_sets(&solve)[2],
        (
            vec!["Gamma Fund".into()],
            "standalone".into(),
            "shared_key_ambiguous".into()
        )
    );
}

#[test]
fn a_key_the_registry_already_answers_is_not_split_around() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");
    let (session, _) = solved(
        &temp,
        &registry,
        "seed",
        &[keyed("a", "Alpha Fund", None)],
        &[],
    );
    commit(&session, "0.1.0");
    assert!(lookup(&temp, &registry, "111").is_some());

    let (_, solve) = solved(&temp, &registry, "review", &pair(), &[reviewed("a", "b")]);
    assert_eq!(solve["summary"]["contradiction"], 1, "{solve}");
    assert!(solve.get("ambiguous_keys").is_none());
    assert!(
        solve["clusters"].as_array().unwrap().iter().any(|cluster| {
            cluster["conflict_reasons"]
                .as_array()
                .is_some_and(|reasons| reasons.contains(&json!("shared_key_in_registry")))
        }),
        "{solve}"
    );

    // The documented way out: detach the key, then solve again.
    let id = lookup(&temp, &registry, "111").expect("held");
    let detach = write_file(
        &temp,
        "detach.jsonl",
        &lines(&[serde_json::to_string(&json!({
            "op": "detach",
            "canonical_id": id,
            "keys": [{"namespace": "cik", "value": "111"}],
            "reviewer": "human:reviewer",
            "evidence_ids": ["review:1"],
            "reason": "two entities carry it"
        }))
        .unwrap()]),
    );
    canon()
        .args(["registry", "correct", "--registry"])
        .arg(&registry)
        .arg("--from")
        .arg(&detach)
        .args(["--next-version", "0.2.0"])
        .assert()
        .success();
    assert_eq!(lookup(&temp, &registry, "111"), None);
    let (session, solve) = solved(&temp, &registry, "again", &pair(), &[reviewed("a", "b")]);
    assert_eq!(solve["summary"]["contradiction"], 0, "{solve}");
    assert_eq!(solve["ambiguous_keys"][0]["value"], "111");
    commit(&session, "0.3.0");
    assert_eq!(lookup(&temp, &registry, "111"), None);
}

/// A row without the shared key, optionally with an identifier of its own.
fn unshared(obs_id: &str, surface: &str, house_id: Option<&str>) -> String {
    serde_json::to_string(&json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": {"house_id": house_id},
        "source": {"channel": "file", "id": "unshared-fixture", "lineage": obs_id}
    }))
    .expect("observation JSON")
}

/// Positive evidence of one kind that nobody reviewed.
fn positive(kind: &str, left: &str, right: &str, lineage: &str) -> String {
    serde_json::to_string(&json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": {"reason": "unreviewed", "rule": "fixture", "left_value": "x",
                  "right_value": "x", "steps": ["fixture"]},
        "source": {"channel": "agent", "id": "positive-fixture", "lineage": lineage,
                   "locator": "row:1", "content_hash": format!("blake3:{}", "b".repeat(64))},
        "asserted_by": "agent:fixture"
    }))
    .expect("positive JSON")
}

/// The ways two rows are joined without a shared key.
fn joins() -> [(&'static str, Vec<String>); 3] {
    [
        (
            "unreviewed-alias",
            vec![alias_unreviewed("a", "b", "lineage-1")],
        ),
        (
            "two-kinds",
            vec![
                positive("attribute_agreement", "a", "b", "lineage-1"),
                positive("name_equivalent", "a", "b", "lineage-2"),
            ],
        ),
        (
            "name-only",
            vec![positive("name_equivalent", "a", "b", "lineage-1")],
        ),
    ]
}

fn alias_unreviewed(left: &str, right: &str, lineage: &str) -> String {
    positive("asserted_alias", left, right, lineage)
}

fn frontier_missing(session: &Path) -> Vec<String> {
    session_json(&["frontier", session.to_str().unwrap(), "--emit", "json"])["work_items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["missing"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn a_reviewed_distinct_splits_a_pair_that_shares_no_key() {
    for (name, join) in joins() {
        let temp = TempDir::new().expect("tempdir");
        let registry = temp.path().join("registry");
        // One side has a key of its own, the other has none.
        let rows = [
            unshared("a", "Alpha Fund", Some("H-A")),
            unshared("b", "Beta Fund", None),
        ];
        let mut evidence = join.clone();
        evidence.push(reviewed("a", "b"));
        let (session, solve) = solved(&temp, &registry, "first", &rows, &evidence);
        assert_eq!(solve["summary"]["contradiction"], 0, "{name}: {solve}");
        assert_eq!(solve["review"], json!([]), "{name}: {solve}");
        assert!(solve.get("ambiguous_keys").is_none(), "{name}: {solve}");
        assert_eq!(
            cluster_sets(&solve),
            [
                (
                    vec!["Alpha Fund".into()],
                    "accepted".into(),
                    "single_keyed".into()
                ),
                (
                    vec!["Beta Fund".into()],
                    "standalone".into(),
                    "reviewed_distinct".into()
                ),
            ],
            "{name}"
        );
        assert!(
            !frontier_missing(&session).contains(&"needs_human".to_string()),
            "{name}"
        );

        let committed = commit(&session, "0.1.0");
        assert_eq!(committed["minted"].as_array().unwrap().len(), 1, "{name}");
        assert_eq!(committed["cannot_link_written"], 1, "{name}");
        assert!(lookup(&temp, &registry, "Alpha Fund").is_some(), "{name}");
        assert_eq!(lookup(&temp, &registry, "Beta Fund"), None, "{name}");

        // A later session restates the positive evidence but not the review:
        // the registry's memory keeps the two apart.
        let (later, solve) = solved(&temp, &registry, "later", &rows, &join);
        assert!(
            cluster_sets(&solve)
                .iter()
                .all(|(surfaces, outcome, _)| surfaces.len() == 1 || outcome == "contradiction"),
            "{name}: {solve}"
        );
        commit(&later, "0.2.0");
        assert_eq!(lookup(&temp, &registry, "Beta Fund"), None, "{name}");
    }
}

#[test]
fn two_split_sides_with_their_own_keys_stay_two_ids_in_any_order() {
    let temp = TempDir::new().expect("tempdir");
    let mut rows = vec![
        unshared("a", "Alpha Fund", Some("H-A")),
        unshared("b", "Beta Fund", Some("H-B")),
    ];
    let join = joins()[1].1.clone();
    let mut evidence = join.clone();
    evidence.push(reviewed("a", "b"));
    let run = |name: &str, rows: &[String], evidence: &[String]| {
        let registry = temp.path().join(format!("{name}-registry"));
        let (session, solve) = solved(&temp, &registry, name, rows, evidence);
        let committed = commit(&session, "0.1.0");
        assert_eq!(committed["minted"].as_array().unwrap().len(), 2, "{name}");
        let memory = fs::read_to_string(registry.join("_escrow/cannot_link.jsonl")).unwrap();
        let artifact = ["clusters", "contradictions", "review", "ambiguous_keys"]
            .map(|field| solve[field].to_string());
        (registry, artifact, memory)
    };
    let (registry, forward, forward_memory) = run("forward", &rows, &evidence);
    rows.reverse();
    evidence.reverse();
    let (_, backward, backward_memory) = run("backward", &rows, &evidence);
    assert_eq!(forward, backward);
    assert_eq!(forward_memory, backward_memory);

    let ids = ["Alpha Fund", "Beta Fund", "H-A", "H-B"].map(|value| {
        lookup(&temp, &registry, value).unwrap_or_else(|| panic!("{value} is committed"))
    });
    assert_ne!(ids[0], ids[1]);
    assert_eq!([&ids[0], &ids[1]], [&ids[2], &ids[3]]);
    let (later, _) = solved(&temp, &registry, "later", &rows, &join);
    assert_eq!(commit(&later, "0.2.0")["minted"], json!([]));
    assert_eq!(
        ["Alpha Fund", "Beta Fund", "H-A", "H-B"]
            .map(|value| lookup(&temp, &registry, value).unwrap()),
        ids
    );
}

#[test]
fn what_a_review_does_not_determine_stays_a_contradiction_without_a_shared_key() {
    let temp = TempDir::new().expect("tempdir");
    let rows = [
        unshared("a", "Alpha Fund", Some("H-A")),
        unshared("b", "Beta Fund", Some("H-B")),
        unshared("c", "Gamma Fund", None),
    ];
    let joined = alias_unreviewed("a", "b", "lineage-1");
    let cases: [(&str, &[String], Vec<String>); 4] = [
        (
            "unreviewed",
            &rows[..2],
            vec![joined.clone(), veto("a", "b")],
        ),
        (
            "disagreeing",
            &rows[..2],
            vec![reviewed("a", "b"), alias("a", "b")],
        ),
        (
            "third-unplaced",
            &rows,
            vec![
                joined.clone(),
                alias_unreviewed("c", "a", "lineage-2"),
                reviewed("a", "b"),
            ],
        ),
        (
            "veto-inside-a-side",
            &rows,
            vec![
                joined.clone(),
                reviewed("a", "b"),
                alias("c", "a"),
                veto("c", "a"),
            ],
        ),
    ];
    for (name, observations, evidence) in cases {
        let registry = temp.path().join(format!("{name}-registry"));
        let (session, solve) = solved(&temp, &registry, name, observations, &evidence);
        assert_eq!(solve["summary"]["contradiction"], 1, "{name}: {solve}");
        assert_eq!(cluster_sets(&solve).len(), 1, "{name}: {solve}");
        assert_eq!(commit(&session, "0.1.0")["minted"], json!([]), "{name}");
    }
}

#[test]
fn two_spellings_the_registry_already_answers_together_are_not_split() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");
    let rows = [
        unshared("a", "Alpha Fund", Some("H-A")),
        unshared("b", "Beta Fund", None),
    ];
    // Both spellings are committed to one ID.
    let (session, _) = solved(&temp, &registry, "seed", &rows, &[alias("a", "b")]);
    commit(&session, "0.1.0");
    let id = lookup(&temp, &registry, "Alpha Fund").expect("seeded");
    assert_eq!(lookup(&temp, &registry, "Beta Fund"), Some(id.clone()));

    let evidence = [alias_unreviewed("a", "b", "lineage-1"), reviewed("a", "b")];
    let (review, solve) = solved(&temp, &registry, "review", &rows, &evidence);
    assert!(
        solve["clusters"].as_array().unwrap().iter().any(|cluster| {
            cluster["outcome"] == "contradiction"
                && cluster["conflict_reasons"]
                    .as_array()
                    .is_some_and(|reasons| reasons.contains(&json!("registry_answers_both_sides")))
        }),
        "{solve}"
    );
    let before = canon::registry::registry_identity(&registry).unwrap();
    let committed = commit(&review, "0.2.0");
    assert_eq!(committed["outcome"], "nothing_to_commit", "{committed}");
    assert_eq!(committed["cannot_link_written"], 0);
    let memory = registry.join("_escrow/cannot_link.jsonl");
    assert!(!memory.exists());
    assert_eq!(
        canon::registry::registry_identity(&registry)
            .unwrap()
            .content_hash,
        before.content_hash
    );

    // Model a registry carrying an invalid pair written by an older version.
    fs::create_dir_all(memory.parent().unwrap()).unwrap();
    fs::write(
        &memory,
        format!(
            "{}\n",
            json!({
                "left_key":"surface:Alpha Fund","right_key":"surface:Beta Fund","reason":"distinct"
            })
        ),
    )
    .unwrap();
    let lint = canon()
        .args(["registry", "lint", registry.to_str().unwrap()])
        .output()
        .unwrap();
    let lint: Value = serde_json::from_slice(&lint.stdout).unwrap();
    assert!(
        lint["findings"].as_array().unwrap().iter().any(|finding| {
            finding["code"] == "cannot_link_violation" && finding["detail"]["canonical_id"] == id
        }),
        "{lint}"
    );
}

#[test]
fn a_value_shared_through_a_side_is_ambiguous_too() {
    let temp = TempDir::new().expect("tempdir");
    let registry = temp.path().join("registry");
    // The reviewer names a and b; c is on b's side and shares a's cik.
    let rows = [
        keyed("a", "Alpha Fund", Some("H-A")),
        unshared("b", "Beta Fund", Some("H-B")),
        keyed("c", "Gamma Fund", None),
    ];
    let (session, solve) = solved(
        &temp,
        &registry,
        "through",
        &rows,
        &[reviewed("a", "b"), alias("c", "b")],
    );
    assert_eq!(solve["summary"]["contradiction"], 0, "{solve}");
    assert_eq!(solve["ambiguous_keys"][0]["value"], "111", "{solve}");
    commit(&session, "0.1.0");
    assert_eq!(lookup(&temp, &registry, "111"), None);
    assert_ne!(
        lookup(&temp, &registry, "Alpha Fund"),
        lookup(&temp, &registry, "Gamma Fund")
    );
    let memory = fs::read_to_string(registry.join("_escrow/cannot_link.jsonl")).unwrap();
    let fact: Value = serde_json::from_str(memory.trim()).expect("one fact");
    assert_eq!(fact["ambiguous_keys"], json!(["cik:111"]));
}

#[test]
fn a_value_commit_would_write_or_memory_would_name_a_side_by_is_not_shared() {
    let temp = TempDir::new().expect("tempdir");
    let row = |obs_id: &str, surface: &str, house_id: &str| {
        serde_json::to_string(&json!({
            "obs_id": obs_id,
            "entity_type": "organisation",
            "surface": surface,
            // Both sort before house_id.
            "keys": {"desk": "D-1", "book": "B-1", "house_id": house_id},
            "source": {"channel": "file", "id": "commit-fixture", "lineage": obs_id}
        }))
        .expect("observation JSON")
    };
    let rows = [row("a", "Alpha Fund", "H-A"), row("b", "Beta Fund", "H-B")];
    // `book` is written by commit; `desk` is only carried.
    let rules = SPLIT_RULES.replace(
        "keys:\n  authoritative: [cik, house_id]\n",
        "keys:\n  cik: {authoritative: true}\n  house_id: {authoritative: true}\n  book: {authoritative: false}\ncommit:\n  key_namespaces: [book]\n",
    );
    let registry = temp.path().join("registry");
    let session = temp.path().join("session");
    init(&registry, &session);
    let observations = write_file(&temp, "obs.jsonl", &lines(&rows));
    let evidence = write_file(
        &temp,
        "ev.jsonl",
        &lines(&[alias_unreviewed("a", "b", "lineage-1"), reviewed("a", "b")]),
    );
    let rules = write_file(&temp, "commit-rules.yaml", &rules);
    let solve = run_session(&session, &observations, &evidence, &rules);
    assert_eq!(solve["summary"]["contradiction"], 0, "{solve}");
    let ambiguous = solve["ambiguous_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["namespace"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ambiguous, ["book"], "{solve}");
    commit(&session, "0.1.0");
    assert_eq!(lookup(&temp, &registry, "B-1"), None);
    let memory = fs::read_to_string(registry.join("_escrow/cannot_link.jsonl")).unwrap();
    let fact: Value = serde_json::from_str(memory.trim()).expect("one fact");
    assert_eq!(fact["left_key"], "house_id:H-A", "{fact}");
    assert_eq!(fact["right_key"], "house_id:H-B", "{fact}");
}

#[test]
fn a_scoped_spelling_is_not_written_across_a_reviewed_distinct() {
    let temp = TempDir::new().expect("tempdir");
    let rows = [
        unshared("a", "Alpha Fund", Some("H-A")),
        unshared("b", "Beta Fund", None),
    ];
    let scoped = serde_json::to_string(&json!({
        "type": "asserted_alias",
        "left": "b",
        "right": "a",
        "basis": {"scope": {"role": "sponsor"}, "subject": "b", "reason": "stated"},
        "source": {"channel": "human", "id": "scoped", "locator": "row:1",
                   "content_hash": format!("blake3:{}", "a".repeat(64))},
        "asserted_by": "human:reviewer"
    }))
    .expect("scoped JSON");
    let registry = temp.path().join("plain");
    let (_, plain) = solved(
        &temp,
        &registry,
        "plain-session",
        &rows,
        std::slice::from_ref(&scoped),
    );
    assert_eq!(
        plain["scoped_aliases"][0]["surface"], "Beta Fund",
        "{plain}"
    );

    let registry = temp.path().join("reviewed");
    let (_, apart) = solved(
        &temp,
        &registry,
        "reviewed-session",
        &rows,
        &[scoped, reviewed("a", "b")],
    );
    assert!(apart.get("scoped_aliases").is_none(), "{apart}");
}

#[test]
fn a_settled_solve_does_not_depend_on_the_order_evidence_arrived() {
    let temp = TempDir::new().expect("tempdir");
    let mut observations = vec![
        keyed("a", "Alpha Fund", Some("H-A")),
        keyed("b", "Beta Fund", Some("H-B")),
        keyed("c", "Gamma Fund", None),
    ];
    let mut evidence = vec![veto("a", "b"), reviewed("a", "b"), alias("c", "a")];
    let solve_bytes = |name: &str, observations: &[String], evidence: &[String]| {
        let registry = temp.path().join(format!("{name}-registry"));
        let (session, _) = solved(&temp, &registry, name, observations, evidence);
        let solve = session_json(&[
            "solve",
            session.to_str().unwrap(),
            "--rules",
            temp.path().join("split-rules.yaml").to_str().unwrap(),
        ]);
        let committed = commit(&session, "0.1.0");
        assert_eq!(committed["cannot_link_written"], 1);
        let memory = fs::read_to_string(registry.join("_escrow/cannot_link.jsonl")).unwrap();
        let artifact = ["clusters", "contradictions", "review", "ambiguous_keys"]
            .map(|field| solve[field].to_string());
        (artifact, memory)
    };
    let forward = solve_bytes("forward", &observations, &evidence);
    observations.reverse();
    evidence.reverse();
    let backward = solve_bytes("backward", &observations, &evidence);
    assert_eq!(forward, backward);
}
