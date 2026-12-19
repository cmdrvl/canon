use assert_cmd::Command;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use tempfile::TempDir;

const RULES: &str = r#"version: canon.entity.session.rules.v1
keys:
  authoritative: [cik, lei]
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

fn observation(
    obs_id: &str,
    lineage: &str,
    surface: &str,
    cik: Option<&str>,
    lei: Option<&str>,
) -> String {
    serde_json::to_string(&json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": {"cik": cik, "lei": lei},
        "source": {"channel": "file", "id": "commit-fixture", "lineage": lineage}
    }))
    .expect("observation JSON")
}

fn write_fixture(temp: &TempDir, name: &str, lines: &[String]) -> PathBuf {
    let path = temp.path().join(name);
    fs::write(&path, format!("{}\n", lines.join("\n"))).expect("fixture");
    path
}

fn stdout_json(assertion: &assert_cmd::assert::Assert) -> Value {
    serde_json::from_slice(&assertion.get_output().stdout).expect("JSON stdout")
}

fn init(temp: &TempDir) -> (PathBuf, PathBuf) {
    let registry = temp.path().join("registry");
    let session = temp.path().join("session");
    canon()
        .args([
            "entity",
            "session",
            "init",
            "--goal",
            "commit acceptance",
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
    (registry, session)
}

fn evidence(left: &str, right: &str) -> String {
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
        "source": {"channel": "agent", "id": "commit-fixture", "lineage": "agent-lineage"},
        "asserted_by": "agent:commit-fixture"
    }))
    .expect("evidence JSON")
}

#[test]
fn standalone_rules_publish_clean_records_and_replay_without_reminting() {
    let temp = TempDir::new().unwrap();
    let (registry, session) = init(&temp);
    let session = session.to_str().unwrap();
    let registry = registry.to_str().unwrap();
    let row = |id, name, origin, key: Option<&str>| {
        json!({"obs_id": id, "surface": name, "entity_type": "organisation",
            "keys": key.map_or_else(|| json!({}), |value| json!({"reference": value})),
            "source": {"channel": "file", "id": id, "ancestry": {
                "status": "known", "origin_source_ids": [origin]}}})
        .to_string()
    };
    let observations = write_fixture(
        &temp,
        "observations.jsonl",
        &[
            row("key-a", "Keyed Firm", "same-source", Some("R-1")),
            row("key-b", "Keyed Firm", "same-source", Some("R-2")),
            row("multi-a", "Clean Firm", "origin-a", None),
            row("multi-b", "Clean Firm", "origin-b", None),
            row("copy-a", "Copied Firm", "copied", None),
            row("copy-b", "Copied Firm", "copied", None),
            row("cash-a", "Idle Cash Fund", "origin-a", None),
            row("cash-b", "Idle Cash Fund", "origin-b", None),
            row("review-a", "Disputed Firm", "origin-a", None),
            row("review-b", "Disputed Firm", "origin-b", None),
            row("other", "Other Firm", "origin-b", None),
        ],
    );
    let rules = write_fixture(
        &temp,
        "rules.yaml",
        &[RULES
            .replace(
                "  authoritative: [cik, lei]",
                "  reference: {authoritative: true, single_valued: false}",
            )
            .replace(
                "  mint_when_authoritative_key: true",
                concat!(
                    "  mint_when_authoritative_key: true\n",
                    "  allow_multi_valued_authoritative_keys: [reference]\n",
                    "  mint_when_min_lineages: 2\n",
                    "  exclude_surface_patterns: ['(?i)cash fund$']",
                ),
            )],
    );
    let rules = rules.to_str().unwrap();
    let asserted = write_fixture(&temp, "review.jsonl", &[evidence("review-a", "other")]);
    canon()
        .args(["session", "ingest", session, observations.to_str().unwrap()])
        .assert()
        .success();
    canon()
        .args(["session", "assert", session, asserted.to_str().unwrap()])
        .assert()
        .success();
    let solved = stdout_json(
        &canon()
            .args(["session", "solve", session, "--rules", rules])
            .assert()
            .success(),
    );
    assert_eq!(solved["summary"]["accepted_standalone_policy"], 1);
    assert_eq!(solved["summary"]["accepted_tier_a"], 1);
    assert_eq!(solved["summary"]["review"], 1);
    let commit = || {
        stdout_json(
            &canon()
                .args(["session", "commit", session, "--bump", "patch"])
                .assert()
                .success(),
        )
    };
    let first = commit();
    assert_eq!(first["minted"].as_array().unwrap().len(), 2);
    assert_eq!(commit()["outcome"], "already_committed");
    canon()
        .args(["registry", "lint", registry])
        .assert()
        .success();
    let tape = write_fixture(
        &temp,
        "names.csv",
        &[
            "name\nKeyed Firm\nR-1\nR-2\nClean Firm\nCopied Firm\nDisputed Firm\nIdle Cash Fund"
                .into(),
        ],
    );
    let result = stdout_json(
        &canon()
            .args([
                tape.to_str().unwrap(),
                "--column",
                "name",
                "--registry",
                registry,
                "--explicit",
                "--plain-json-values",
                "--no-witness",
            ])
            .assert()
            .code(1),
    );
    assert_eq!(
        result["summary"],
        json!({"total":7,"resolved":4,"unresolved":3})
    );
    let mappings = result["mappings"].as_array().unwrap();
    let id = |input| {
        mappings
            .iter()
            .find(|mapping| mapping["input"] == input)
            .unwrap()["canonical_id"]
            .as_str()
            .unwrap()
    };
    assert_eq!(id("Keyed Firm"), id("R-1"));
    assert_eq!(id("Keyed Firm"), id("R-2"));
    assert_ne!(id("Keyed Firm"), id("Clean Firm"));
    let single = write_fixture(
        &temp,
        "single.yaml",
        &[fs::read_to_string(rules)
            .unwrap()
            .replace("min_lineages: 2", "min_lineages: 1")],
    );
    let solved = stdout_json(
        &canon()
            .args([
                "session",
                "solve",
                session,
                "--rules",
                single.to_str().unwrap(),
            ])
            .assert()
            .success(),
    );
    assert_eq!(solved["summary"]["accepted_standalone_policy"], 1);
    let policy_cluster = solved["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cluster| cluster["tier"] == "POLICY")
        .unwrap();
    assert_eq!(policy_cluster["surfaces"], json!(["Copied Firm"]));
    assert_eq!(commit()["minted"].as_array().unwrap().len(), 1);
}

#[test]
fn adjudications_import_preserves_alias_and_relation_semantics() {
    let temp = TempDir::new().unwrap();
    let (registry, session) = init(&temp);
    let session = session.to_str().unwrap();
    let registry = registry.to_str().unwrap();
    let rows = write_fixture(
        &temp,
        "observations.jsonl",
        &[
            observation("left", "source-a", "Cedar Company", Some("700"), None),
            observation("alias", "source-b", "Cedar Co", None, None),
            observation("affiliate", "source-c", "Pine LLC", Some("701"), None),
        ],
    );
    canon()
        .args(["session", "ingest", session, rows.to_str().unwrap()])
        .assert()
        .success();
    let yaml = r#"schema_version: canon.session.adjudications.v1
asserted_by: human:reviewer
decisions:
  - id: cedar
    type: asserted_alias
    left: {surface: Cedar Company}
    right: {observation_id: alias}
    rationale: The appearance names the same legal party.
    citations: ['source-a:row-12']
  - id: affiliate
    type: related
    relation: affiliate_of
    left: {observation_id: left}
    right: {surface: Pine LLC, entity_type: organisation}
    rationale: The filing records an affiliate.
    citations: ['source-c:row-25']
"#;
    let bad = write_fixture(
        &temp,
        "bad.yaml",
        &[yaml.replace("surface: Pine LLC", "surface: Missing")],
    );
    let good = write_fixture(&temp, "review.yaml", &[yaml.into()]);
    canon()
        .args([
            "session",
            "assert",
            session,
            "--adjudications",
            bad.to_str().unwrap(),
        ])
        .assert()
        .code(2);
    let import = || {
        stdout_json(
            &canon()
                .args([
                    "session",
                    "assert",
                    session,
                    "--adjudications",
                    good.to_str().unwrap(),
                ])
                .assert()
                .success(),
        )
    };
    assert_eq!(import()["accepted"], 2);
    assert_eq!(import()["already_present"], 2);
    let rules = write_fixture(&temp, "rules.yaml", &[RULES.into()]);
    canon()
        .args([
            "session",
            "solve",
            session,
            "--rules",
            rules.to_str().unwrap(),
        ])
        .assert()
        .success();
    let commit = stdout_json(
        &canon()
            .args(["session", "commit", session, "--bump", "patch"])
            .assert()
            .success(),
    );
    assert_eq!(commit["minted"].as_array().unwrap().len(), 2);
    assert_eq!(commit["relations_written"], 1);
    let aliases: Vec<Value> =
        serde_json::from_slice(&fs::read(PathBuf::from(registry).join("aliases.json")).unwrap())
            .unwrap();
    let id = |input| {
        aliases
            .iter()
            .find(|alias| alias["input"] == input)
            .unwrap()["canonical_id"]
            .as_str()
            .unwrap()
    };
    assert_eq!(id("Cedar Company"), id("Cedar Co"));
    assert_ne!(id("Cedar Co"), id("Pine LLC"));
    let conflicting = write_fixture(
        &temp,
        "conflicting.yaml",
        &[yaml.replace(
            "right: {observation_id: alias}",
            "right: {observation_id: affiliate}",
        )],
    );
    canon()
        .args([
            "session",
            "assert",
            session,
            "--adjudications",
            conflicting.to_str().unwrap(),
        ])
        .assert()
        .success();
    let solve = stdout_json(
        &canon()
            .args([
                "session",
                "solve",
                session,
                "--rules",
                rules.to_str().unwrap(),
            ])
            .assert()
            .success(),
    );
    assert!(
        solve["contradictions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                let surfaces = row["surfaces"].as_array().unwrap();
                surfaces.contains(&json!("Cedar Company")) && surfaces.contains(&json!("Pine LLC"))
            }),
        "{solve}"
    );
    let commit = stdout_json(
        &canon()
            .args(["session", "commit", session, "--bump", "patch"])
            .assert()
            .code(1),
    );
    assert_eq!(commit["outcome"], "nothing_to_commit");
    assert!(commit["minted"].as_array().unwrap().is_empty());
    assert!(commit["attached"].as_array().unwrap().is_empty());
    assert_eq!(commit["registries"][0]["changed_files"], json!([]));
}

#[cfg(feature = "scale")]
#[test]
fn seeded_commit_replays_fifty_thousand_observations() {
    use std::{
        io::{BufWriter, Write},
        time::Instant,
    };

    let temp = TempDir::new().unwrap();
    let (registry, session) = init(&temp);
    let registry = registry.to_str().unwrap();
    let session = session.to_str().unwrap();
    let meta_path = PathBuf::from(registry).join("registry.json");
    let mut meta: Value = serde_json::from_slice(&fs::read(&meta_path).unwrap()).unwrap();
    meta["entry_count"] = json!(30_000);
    fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
    let aliases = (1..=30_000).map(|id| json!({"input": format!("Existing {id}"),
        "canonical_id": format!("ORG-{id:03}"), "canonical_type": "organisation", "rule_id": "FIXTURE"}))
        .collect::<Vec<_>>();
    fs::write(
        PathBuf::from(registry).join("aliases.json"),
        serde_json::to_vec(&aliases).unwrap(),
    )
    .unwrap();
    let data = temp.path().join("observations.jsonl");
    let mut rows = BufWriter::new(fs::File::create(&data).unwrap());
    for index in 0..50_000 {
        let subject = index % 25_000;
        let name = format!("New subject {subject}");
        let cik = (subject >= 15_000).then(|| (7_000_000 + subject).to_string());
        writeln!(
            rows,
            "{}",
            observation(
                &format!("row-{index}"),
                &format!("source-{}", index % 100),
                &name,
                cik.as_deref(),
                None
            )
        )
        .unwrap();
    }
    rows.flush().unwrap();
    canon()
        .args(["session", "ingest", session, data.to_str().unwrap()])
        .assert()
        .success();
    let data = temp.path().join("evidence.jsonl");
    let mut rows = BufWriter::new(fs::File::create(&data).unwrap());
    for index in 0..80_000 {
        let left = index % 10_000;
        let right = 10_000 + index / 10_000 * 500 + left % 500;
        let kind = if index < 20_000 {
            "distinct"
        } else {
            "attribute_agreement"
        };
        writeln!(rows, "{}", json!({"type":kind,"left":format!("row-{left}"),"right":format!("row-{right}"),
            "basis":{"rule":"fixture comparison","left_value":"l","right_value":"r","steps":["compare"], "authority":"authoritative_incompatibility"},
            "source":{"channel":"file","id":format!("evidence-{index}"),"lineage":format!("source-{}", left % 100)},
            "asserted_by":"script:scale-fixture"})).unwrap();
    }
    rows.flush().unwrap();
    let asserted = stdout_json(
        &canon()
            .args(["session", "assert", session, data.to_str().unwrap()])
            .assert()
            .success(),
    );
    assert_eq!(asserted["accepted"], 80_000);
    let rules = write_fixture(&temp, "rules.yaml", &[RULES.into()]);
    canon()
        .args([
            "session",
            "solve",
            session,
            "--rules",
            rules.to_str().unwrap(),
        ])
        .assert()
        .success();
    let start = Instant::now();
    let commit = || {
        stdout_json(
            &canon()
                .args(["session", "commit", session, "--bump", "patch"])
                .assert()
                .success(),
        )
    };
    let first = commit();
    eprintln!(
        "50,000 observations, 80,000 assertions, 30,000 incumbent aliases: commit {:?}",
        start.elapsed()
    );
    assert_eq!(first["minted"].as_array().unwrap().len(), 10_000);
    assert_eq!(first["cannot_link_written"], 20_000);
    let replay = commit();
    assert_eq!(replay["outcome"], "already_committed");
    assert_eq!(first["closure_set_hash"], replay["closure_set_hash"]);
    canon()
        .args(["registry", "lint", registry])
        .assert()
        .success();
    let tape = write_fixture(
        &temp,
        "names.csv",
        &["name\nNew subject 15000\nExisting 1\nNew subject 0".into()],
    );
    let result = stdout_json(
        &canon()
            .args([
                tape.to_str().unwrap(),
                "--column",
                "name",
                "--registry",
                registry,
                "--no-witness",
            ])
            .assert()
            .code(1),
    );
    assert_eq!(
        result["summary"],
        json!({"total":3,"resolved":2,"unresolved":1})
    );
}

#[test]
fn session_commit_mints_exact_clusters_and_plain_lookup_resolves_variants() {
    let temp = TempDir::new().expect("tempdir");
    let (registry, session) = init(&temp);
    let observations = write_fixture(
        &temp,
        "observations.jsonl",
        &[
            observation("r1", "fund-a", "Medline Borrower, LP", Some("111"), None),
            observation(
                "r2",
                "fund-b",
                "Mozart Borrower LP (dba Medline)",
                Some("111"),
                None,
            ),
            observation(
                "r3",
                "fund-a",
                "Acme Holdings Inc",
                None,
                Some("CANONFIXT0000000AA49"),
            ),
            observation(
                "r4",
                "fund-b",
                "Acme Hldgs",
                None,
                Some("CANONFIXT0000000AA49"),
            ),
            observation("r5", "fund-a", "Zeta Corp", Some("222"), None),
            observation("r6", "fund-b", "Zeta Corporation", Some("222"), None),
            observation("review-a", "fund-a", "Review Borrower", None, None),
            observation("review-b", "fund-b", "Review Parent", None, None),
            observation("apex-a", "fund-a", "Apex LLC", Some("333"), None),
            observation("apex-b", "fund-b", "Apex LLC", Some("444"), None),
        ],
    );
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

    let assertions = write_fixture(&temp, "evidence.jsonl", &[evidence("review-a", "review-b")]);
    canon()
        .args([
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            assertions.to_str().expect("evidence path"),
        ])
        .assert()
        .success();
    let rules = write_fixture(&temp, "rules.yaml", &[RULES.trim_end().to_string()]);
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
        .success();

    let commit = canon()
        .args([
            "entity",
            "session",
            "commit",
            session.to_str().expect("session path"),
            "--next-version",
            "0.1.0",
        ])
        .assert()
        .success();
    let commit_json = stdout_json(&commit);
    assert_eq!(commit_json["outcome"], "committed");
    assert_eq!(commit_json["registry"]["version_after"], "0.1.0");
    assert_eq!(commit_json["minted"].as_array().expect("minted").len(), 3);
    for minted in commit_json["minted"].as_array().expect("minted") {
        assert!(minted["outcome_ref"].as_str().is_some());
        assert!(minted["closure_hash"].as_str().is_some());
    }
    assert!(commit_json["skipped"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| row["reason"] == "standalone")
            || rows.iter().any(|row| row["reason"] == "review")
            || rows.iter().any(|row| row["reason"] == "contradiction")
    }));

    // Spellings land in the alias file; key values land in `keys.<namespace>.json`.
    let mut all_aliases = serde_json::from_slice::<Vec<Value>>(
        &fs::read(registry.join("aliases.json")).expect("aliases registry file"),
    )
    .expect("aliases JSON");
    for namespace in ["cik", "lei"] {
        let key_file = registry.join(format!("keys.{namespace}.json"));
        let keys = serde_json::from_slice::<Vec<Value>>(&fs::read(&key_file).expect("key file"))
            .expect("key file JSON");
        assert!(!keys.is_empty(), "{namespace} key aliases were committed");
        for key in &keys {
            assert_eq!(
                key["rule_id"],
                format!("SESSION_KEY_{}", namespace.to_uppercase())
            );
            assert_eq!(key["namespace"]["class"], "external_global_id");
        }
        all_aliases.extend(keys);
    }
    let aliases = Value::Array(all_aliases);
    for input in [
        "Medline Borrower, LP",
        "Mozart Borrower LP (dba Medline)",
        "111",
        "Acme Holdings Inc",
        "Acme Hldgs",
        "CANONFIXT0000000AA49",
        "Zeta Corp",
        "Zeta Corporation",
        "222",
    ] {
        assert!(
            aliases
                .as_array()
                .expect("aliases array")
                .iter()
                .any(|entry| entry["input"] == input),
            "missing committed alias {input}"
        );
    }

    let lookup_input = write_fixture(
        &temp,
        "lookup.jsonl",
        &[
            serde_json::to_string(&json!({"name": "Medline Borrower, LP"})).unwrap(),
            serde_json::to_string(&json!({"name": "Mozart Borrower LP (dba Medline)"})).unwrap(),
            serde_json::to_string(&json!({"name": "111"})).unwrap(),
        ],
    );
    let lookup = canon()
        .args([
            lookup_input.to_str().expect("lookup path"),
            "--registry",
            registry.to_str().expect("registry path"),
            "--column",
            "name",
        ])
        .assert()
        .success();
    let lookup_json = stdout_json(&lookup);
    assert_eq!(lookup_json["summary"]["resolved"], 3);
    assert_eq!(
        lookup_json["mappings"][0]["canonical_id"],
        lookup_json["mappings"][1]["canonical_id"]
    );
    assert_eq!(
        lookup_json["mappings"][0]["canonical_id"],
        lookup_json["mappings"][2]["canonical_id"]
    );

    let negative = write_fixture(
        &temp,
        "negative.jsonl",
        &[
            serde_json::to_string(&json!({"name": "Apex LLC"})).unwrap(),
            serde_json::to_string(&json!({"name": "Review Borrower"})).unwrap(),
        ],
    );
    let unresolved = canon()
        .args([
            negative.to_str().expect("negative path"),
            "--registry",
            registry.to_str().expect("registry path"),
            "--column",
            "name",
        ])
        .assert()
        .code(1);
    let unresolved_json = stdout_json(&unresolved);
    assert_eq!(unresolved_json["summary"]["unresolved"], 2);

    let registry_before_repeat = fs::read(registry.join("registry.json")).expect("registry");
    let aliases_before_repeat = fs::read(registry.join("aliases.json")).expect("aliases");
    let repeat = canon()
        .args([
            "entity",
            "session",
            "commit",
            session.to_str().expect("session path"),
            "--next-version",
            "0.1.0",
        ])
        .assert()
        .success();
    assert_eq!(stdout_json(&repeat)["outcome"], "already_committed");
    assert_eq!(
        fs::read(registry.join("registry.json")).expect("registry"),
        registry_before_repeat
    );
    assert_eq!(
        fs::read(registry.join("aliases.json")).expect("aliases"),
        aliases_before_repeat
    );

    let extra = write_fixture(
        &temp,
        "extra.jsonl",
        &[observation(
            "extra",
            "fund-c",
            "New Surface",
            Some("999"),
            None,
        )],
    );
    canon()
        .args([
            "entity",
            "session",
            "ingest",
            session.to_str().expect("session path"),
            extra.to_str().expect("extra path"),
        ])
        .assert()
        .success();
    let stale = canon()
        .args([
            "entity",
            "session",
            "commit",
            session.to_str().expect("session path"),
            "--next-version",
            "0.1.0",
        ])
        .assert()
        .code(2);
    let stale_output = String::from_utf8_lossy(&stale.get_output().stdout);
    assert!(stale_output.contains("stale_solve"), "{stale_output}");
}
