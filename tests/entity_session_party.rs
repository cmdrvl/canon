#![forbid(unsafe_code)]

//! Party grains in the shared session solver: a person, an org, a trust, a
//! fund and an spe are five registry kinds. A relation may cross two of them;
//! identity never does, and two names that differ only in a series number
//! never merge.
//!
//! Every flow runs the public binary through
//! `init -> ingest -> derive / assert -> solve -> commit -> exact lookup`. The
//! names are invented.

use assert_cmd::Command;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const RULES: &str = r#"version: canon.entity.session.rules.v1
keys:
  cik: {authoritative: true, single_valued: true}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 2
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
"#;

const GRAINS: [(&str, &str); 5] = [
    ("fund", "FND"),
    ("org", "ORG"),
    ("person", "PER"),
    ("spe", "SPE"),
    ("trust", "TRU"),
];

fn canon() -> Command {
    Command::new(env!("CARGO_BIN_EXE_canon"))
}

fn p(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn stdout_json(output: &std::process::Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "JSON stdout ({error}): stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn run(args: &[&str], expected_exit: i32) -> std::process::Output {
    let output = canon().args(args).output().expect("canon runs");
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "args={args:?} stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// One observation. A CIK makes it committable on its own; `""` leaves it
/// with no key, so only evidence can place it.
fn observation(obs_id: &str, grain: &str, surface: &str, cik: &str) -> String {
    let keys = if cik.is_empty() {
        json!({})
    } else {
        json!({"cik": cik})
    };
    serde_json::to_string(&json!({
        "obs_id": obs_id,
        "entity_type": grain,
        "surface": surface,
        "keys": keys,
        "source": {"channel": "fixture", "id": obs_id, "lineage": obs_id}
    }))
    .expect("observation JSON")
}

/// Two independent sources claiming the two Apex funds are one: enough for an
/// accepted tier B merge when nothing vetoes it.
fn apex_merge_claims() -> Vec<String> {
    vec![
        support(
            "same_slot",
            "a2",
            "a3",
            json!({"rule": "same deal and role", "left_value": "deal-1:borrower", "right_value": "deal-1:borrower"}),
            "slots",
        ),
        support(
            "name_equivalent",
            "a2",
            "a3",
            json!({"rule": "drop trailing token", "left_value": "apex capital fund", "right_value": "apex capital fund", "steps": ["drop_trailing_token"]}),
            "names",
        ),
    ]
}

fn relation(kind: &str, subject: &str, object: &str) -> String {
    serde_json::to_string(&json!({
        "type": "related",
        "left": subject,
        "right": object,
        "basis": {"relation": kind, "subject": subject},
        "source": {"channel": "fixture", "id": kind, "lineage": kind},
        "asserted_by": "agent:party-fixture"
    }))
    .expect("relation JSON")
}

fn support(kind: &str, left: &str, right: &str, basis: Value, lineage: &str) -> String {
    serde_json::to_string(&json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": basis,
        "source": {"channel": "fixture", "id": lineage, "lineage": lineage},
        "asserted_by": "agent:party-fixture"
    }))
    .expect("support JSON")
}

struct Fixture {
    _temp: TempDir,
    root: PathBuf,
    session: PathBuf,
    rules: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().expect("tempdir");
        let root = temp.path().to_path_buf();
        let mut map = String::from("version: canon.session.registries.v1\nkinds:\n");
        for (grain, prefix) in GRAINS {
            map.push_str(&format!(
                "  {grain}:\n    registry: {}\n    registry_id: {grain}s\n    prefix: {prefix}\n    zero_pad: 3\n    canonical_type: {grain}\n    alias_file: aliases.json\n",
                root.join(grain).display()
            ));
        }
        let map_path = root.join("registries.yaml");
        fs::write(&map_path, map).expect("registries map");
        let rules = root.join("rules.yaml");
        fs::write(&rules, RULES).expect("rules");
        let session = root.join("session");
        run(
            &[
                "session",
                "init",
                "--goal",
                "party identity",
                "--work-dir",
                p(&session),
                "--registries",
                p(&map_path),
            ],
            0,
        );
        Self {
            _temp: temp,
            root,
            session,
            rules,
        }
    }

    fn write(&self, name: &str, lines: &[String]) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, format!("{}\n", lines.join("\n"))).expect("fixture file");
        path
    }

    fn ingest(&self, lines: &[String]) {
        let input = self.write("observations.jsonl", lines);
        run(&["session", "ingest", p(&self.session), p(&input)], 0);
    }

    fn assert_evidence(&self, lines: &[String], expected_exit: i32) -> Value {
        let input = self.write("evidence.jsonl", lines);
        stdout_json(&run(
            &["session", "assert", p(&self.session), p(&input)],
            expected_exit,
        ))
    }

    fn derive(&self) -> Value {
        stdout_json(&run(
            &["session", "derive", p(&self.session), "--emit", "json"],
            0,
        ))
    }

    fn solve(&self) -> Value {
        stdout_json(&run(
            &[
                "session",
                "solve",
                p(&self.session),
                "--rules",
                p(&self.rules),
            ],
            0,
        ))
    }

    fn commit(&self) -> Value {
        stdout_json(&run(
            &["session", "commit", p(&self.session), "--bump", "patch"],
            0,
        ))
    }

    /// Exact lookup of one value in one grain's registry.
    fn lookup(&self, grain: &str, value: &str) -> Option<String> {
        let input = self.root.join("lookup.csv");
        fs::write(&input, format!("name\n\"{value}\"\n")).expect("lookup input");
        let output = canon()
            .arg(&input)
            .arg("--registry")
            .arg(self.root.join(grain))
            .arg("--column")
            .arg("name")
            .args(["--emit", "json", "--explicit", "--plain-json-values"])
            .output()
            .expect("lookup runs");
        let payload: Value = serde_json::from_slice(&output.stdout).expect("lookup JSON");
        payload["mappings"][0]["canonical_id"]
            .as_str()
            .map(str::to_string)
    }

    /// Every committed relation fact across the grain registries.
    fn relation_facts(&self) -> Vec<Value> {
        let mut facts = Vec::new();
        for (grain, _) in GRAINS {
            let Ok(text) = fs::read_to_string(self.root.join(grain).join("relations.jsonl")) else {
                continue;
            };
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                facts.push(serde_json::from_str(line).expect("relation fact"));
            }
        }
        facts
    }
}

fn find_fact<'a>(facts: &'a [Value], subject: &str, relation: &str, object: &str) -> &'a Value {
    facts
        .iter()
        .find(|fact| {
            fact["subject"]["identity_id"] == subject
                && fact["relation"]["value"] == relation
                && fact["object"]["identity_id"] == object
        })
        .unwrap_or_else(|| panic!("no fact {subject} {relation} {object} in {facts:?}"))
}

fn contradictions_with<'a>(solve: &'a Value, reason: &str) -> Vec<&'a Value> {
    solve["contradictions"]
        .as_array()
        .expect("contradictions")
        .iter()
        .filter(|item| item["reason"] == reason)
        .collect()
}

/// The surfaces of every cluster solve did not contradict. A vetoed pair is
/// still listed together, as one cluster with outcome `contradiction`, which
/// commit skips; that is a report of the conflict, not a merge.
fn cluster_surfaces(solve: &Value) -> Vec<Vec<String>> {
    solve["clusters"]
        .as_array()
        .expect("clusters")
        .iter()
        .filter(|cluster| cluster["outcome"] != "contradiction")
        .map(|cluster| {
            cluster["surfaces"]
                .as_array()
                .expect("surfaces")
                .iter()
                .map(|surface| surface.as_str().expect("surface").to_string())
                .collect()
        })
        .collect()
}

fn share_a_cluster(solve: &Value, left: &str, right: &str) -> bool {
    cluster_surfaces(solve).iter().any(|surfaces| {
        surfaces.iter().any(|surface| surface == left)
            && surfaces.iter().any(|surface| surface == right)
    })
}

#[test]
fn derive_relates_a_trust_to_the_person_it_names_and_they_keep_separate_ids() {
    let fixture = Fixture::new();
    fixture.ingest(&[
        observation("p1", "person", "John A. Smith", "0000000101"),
        observation(
            "t1",
            "trust",
            "The John A. Smith Revocable Trust",
            "0000000102",
        ),
    ]);

    let derived = fixture.derive();
    assert_eq!(derived["names"]["trust_relations_written"], 1, "{derived}");
    assert_eq!(derived["records_by_type"]["related"], 1, "{derived}");

    let solve = fixture.solve();
    assert_eq!(solve["summary"]["contradiction"], 0, "{solve}");
    assert_eq!(solve["summary"]["relations"], 1, "{solve}");
    assert_eq!(solve["relations"][0]["relation"], "trust_of");
    assert_eq!(solve["relations"][0]["subject_entity_type"], "trust");
    assert_eq!(solve["relations"][0]["object_entity_type"], "person");
    assert!(!share_a_cluster(
        &solve,
        "John A. Smith",
        "The John A. Smith Revocable Trust"
    ));

    assert_eq!(fixture.commit()["outcome"], "committed");
    let person = fixture
        .lookup("person", "John A. Smith")
        .expect("person id");
    let trust = fixture
        .lookup("trust", "The John A. Smith Revocable Trust")
        .expect("trust id");
    assert!(person.starts_with("PER-"), "{person}");
    assert!(trust.starts_with("TRU-"), "{trust}");
    // One grain's registry does not know the other's name.
    assert_eq!(fixture.lookup("trust", "John A. Smith"), None);
    let facts = fixture.relation_facts();
    let fact = find_fact(&facts, &trust, "trust_of", &person);
    assert_eq!(fact["identity_implication"]["mode"], "none");

    let trust_registry = fixture.root.join("trust");
    let metadata: Value =
        serde_json::from_slice(&fs::read(trust_registry.join("registry.json")).unwrap()).unwrap();
    assert_eq!(metadata["grain"], "trust");
    run(
        &["registry", "lint", p(&trust_registry), "--emit", "json"],
        0,
    );

    let reopen = |name: &str, map: &Path, exit| {
        stdout_json(&run(
            &[
                "session",
                "init",
                "--goal",
                "party identity",
                "--work-dir",
                p(&fixture.root.join(name)),
                "--registries",
                p(map),
                "--emit",
                "json",
            ],
            exit,
        ))
    };
    let original_map = fixture.root.join("registries.yaml");
    let round_two = reopen("round-two", &original_map, 0);
    assert!(
        round_two.get("unresolved_external_relations").is_none(),
        "{round_two}"
    );

    let map_text = fs::read_to_string(original_map).unwrap();
    let absent_person = fixture.write(
        "missing-person.yaml",
        &[map_text.replace(
            p(&fixture.root.join("person")),
            p(&fixture.root.join("empty-person")),
        )],
    );
    let refusal = reopen("round-two-missing", &absent_person, 2);
    assert_eq!(refusal["refusal"]["code"], "E_BAD_REGISTRY", "{refusal}");
    assert!(
        refusal.to_string().contains("relation_endpoint_unknown"),
        "{refusal}"
    );

    let (before, rest) = map_text.split_once("  person:\n").unwrap();
    let (_, after) = rest.split_once("  spe:\n").unwrap();
    let external_map = fixture.write(
        "external-person.yaml",
        &[format!("{before}  spe:\n{after}")],
    );
    let external = reopen("round-two-external", &external_map, 0);
    assert_eq!(
        external["unresolved_external_relations"][0]["code"],
        "relation_endpoint_unresolved_external",
        "{external}"
    );
}

#[test]
fn asserted_relations_cross_party_grains_without_merging_their_ends() {
    let fixture = Fixture::new();
    fixture.ingest(&[
        observation("o1", "org", "Quill Harbor Partners LLC", "0000000201"),
        observation(
            "s1",
            "spe",
            "Quill Harbor 12 Main Street Owner LLC",
            "0000000202",
        ),
        observation("p1", "person", "Mara Ellison", "0000000203"),
        observation(
            "f1",
            "fund",
            "Quill Harbor Credit Fund II, LP",
            "0000000204",
        ),
    ]);
    let accepted = fixture.assert_evidence(
        &[
            relation("sponsors", "o1", "s1"),
            relation("guarantees", "p1", "s1"),
            relation("manages", "o1", "f1"),
        ],
        0,
    );
    assert_eq!(accepted["accepted"], 3, "{accepted}");

    let solve = fixture.solve();
    assert_eq!(solve["summary"]["contradiction"], 0, "{solve}");
    assert_eq!(solve["summary"]["relations"], 3, "{solve}");
    assert_eq!(solve["summary"]["cluster_count"], 4, "{solve}");

    assert_eq!(fixture.commit()["outcome"], "committed");
    let org = fixture.lookup("org", "Quill Harbor Partners LLC").unwrap();
    let spe = fixture
        .lookup("spe", "Quill Harbor 12 Main Street Owner LLC")
        .unwrap();
    let person = fixture.lookup("person", "Mara Ellison").unwrap();
    let fund = fixture
        .lookup("fund", "Quill Harbor Credit Fund II, LP")
        .unwrap();
    let facts = fixture.relation_facts();
    assert_eq!(facts.len(), 3, "{facts:?}");
    for (subject, name, object) in [
        (&org, "sponsors", &spe),
        (&person, "guarantees", &spe),
        (&org, "manages", &fund),
    ] {
        let fact = find_fact(&facts, subject, name, object);
        assert_eq!(
            fact["relation"]["vocabulary"],
            "canon.entity.session.party_relations"
        );
        assert_eq!(fact["identity_implication"]["mode"], "none");
    }
}

#[test]
fn a_relation_against_its_direction_and_identity_across_grains_are_contradicted() {
    let fixture = Fixture::new();
    fixture.ingest(&[
        observation("p1", "person", "John A. Smith", "0000000301"),
        observation("t1", "trust", "John A. Smith", "0000000301"),
        observation("o1", "org", "Quill Harbor Partners LLC", "0000000302"),
        observation(
            "f1",
            "fund",
            "Quill Harbor Credit Fund II, LP",
            "0000000303",
        ),
    ]);
    fixture.assert_evidence(
        &[
            // The same spelling and the same key, in two grains: still two parties.
            support(
                "name_equivalent",
                "p1",
                "t1",
                json!({"rule": "casefold", "left_value": "john a. smith", "right_value": "john a. smith", "steps": ["casefold"]}),
                "names",
            ),
            support(
                "same_key",
                "p1",
                "t1",
                json!({"namespace": "cik", "left_value": "0000000301", "right_value": "0000000301"}),
                "keys",
            ),
            // A fund does not manage the org; the triple runs the other way.
            relation("manages", "f1", "o1"),
        ],
        0,
    );

    let solve = fixture.solve();
    let mismatches = contradictions_with(&solve, "grain_mismatch");
    assert_eq!(mismatches.len(), 3, "{solve}");
    assert_eq!(solve["summary"]["relations"], 0, "{solve}");
    assert_eq!(solve["summary"]["cluster_count"], 4, "{solve}");

    assert_eq!(fixture.commit()["outcome"], "committed");
    let person = fixture.lookup("person", "John A. Smith").expect("person");
    let trust = fixture.lookup("trust", "John A. Smith").expect("trust");
    assert!(person.starts_with("PER-") && trust.starts_with("TRU-"));
    assert!(fixture.relation_facts().is_empty());
}

#[test]
fn names_that_differ_only_in_their_series_number_are_vetoed_and_never_merge() {
    let fixture = Fixture::new();
    fixture.ingest(&[
        observation("a2", "fund", "Apex Capital Fund II, LP", ""),
        observation("a3", "fund", "Apex Capital Fund III, LP", ""),
        observation("b8", "fund", "Beacon Capital VIII", "0000000408"),
        observation("b9", "fund", "Beacon Capital IX", "0000000409"),
        // The same series written two ways is not a conflict.
        observation("b9b", "fund", "BEACON CAPITAL 9", "0000000409"),
    ]);

    let derived = fixture.derive();
    // Apex II/III, Beacon VIII/IX and Beacon VIII/9. Not Beacon IX/9.
    assert_eq!(derived["fund_series"]["names_with_series"], 5, "{derived}");
    assert_eq!(derived["fund_series"]["distinct_records"], 3, "{derived}");
    assert_eq!(derived["records_by_type"]["distinct"], 3, "{derived}");

    // Two independent sources then claim Apex II and III are one fund. The
    // control test below shows the same claims merge them without the veto.
    fixture.assert_evidence(&apex_merge_claims(), 0);

    let solve = fixture.solve();
    assert!(!share_a_cluster(
        &solve,
        "Apex Capital Fund II, LP",
        "Apex Capital Fund III, LP"
    ));
    assert!(!share_a_cluster(
        &solve,
        "Beacon Capital VIII",
        "Beacon Capital IX"
    ));
    assert!(share_a_cluster(
        &solve,
        "Beacon Capital IX",
        "BEACON CAPITAL 9"
    ));
    assert_eq!(solve["summary"]["accepted_tier_b"], 0, "{solve}");
    // The Apex pair is reported as contradicted by the veto, and commit mints
    // nothing for it.
    let vetoed = contradictions_with(&solve, "distinct");
    assert!(
        vetoed.iter().any(|item| {
            item["obs_ids"] == json!(["a2", "a3"])
                && item["evidence_ids"]
                    .as_array()
                    .is_some_and(|ids| ids.len() == 3)
        }),
        "{solve}"
    );

    let committed = fixture.commit();
    assert_eq!(committed["outcome"], "committed");
    assert!(
        committed["skipped"]
            .as_array()
            .expect("skipped")
            .iter()
            .any(|skip| skip["reason"] == "contradiction"),
        "{committed}"
    );
    assert_eq!(fixture.lookup("fund", "Apex Capital Fund II, LP"), None);
    assert_eq!(fixture.lookup("fund", "Apex Capital Fund III, LP"), None);
    assert_ne!(
        fixture.lookup("fund", "Beacon Capital VIII").unwrap(),
        fixture.lookup("fund", "Beacon Capital IX").unwrap()
    );
}

#[test]
fn without_the_veto_the_same_two_claims_do_merge_the_funds() {
    // The control for the test above: the same observations and the same two
    // claims, with derive not run. They merge, so it is the veto that keeps
    // the two funds apart there.
    let fixture = Fixture::new();
    fixture.ingest(&[
        observation("a2", "fund", "Apex Capital Fund II, LP", ""),
        observation("a3", "fund", "Apex Capital Fund III, LP", ""),
    ]);
    fixture.assert_evidence(&apex_merge_claims(), 0);
    let solve = fixture.solve();
    assert_eq!(solve["summary"]["accepted_tier_b"], 1, "{solve}");
    assert!(
        share_a_cluster(
            &solve,
            "Apex Capital Fund II, LP",
            "Apex Capital Fund III, LP"
        ),
        "{solve}"
    );
}

#[test]
fn a_stem_shared_by_too_many_names_is_reported_and_not_compared() {
    let fixture = Fixture::new();
    let mut rows = (1..=201)
        .map(|n| observation(&format!("l{n}"), "org", &format!("Loan {n}"), ""))
        .collect::<Vec<_>>();
    rows.push(observation("b8", "fund", "Beacon Capital VIII", ""));
    rows.push(observation("b9", "fund", "Beacon Capital IX", ""));
    fixture.ingest(&rows);

    let derived = fixture.derive();
    assert_eq!(
        derived["fund_series"]["names_with_series"], 203,
        "{derived}"
    );
    assert_eq!(
        derived["fund_series"]["stems_not_compared"],
        json!(["org:loan"]),
        "{derived}"
    );
    // Only the Beacon pair is compared.
    assert_eq!(derived["fund_series"]["distinct_records"], 1, "{derived}");
}
