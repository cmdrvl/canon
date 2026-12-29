//! Public-command acceptance for `canon entity session explain` and
//! read-only `session solve --what-if`.

use assert_cmd::Command;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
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

fn canon() -> Command {
    Command::new(env!("CARGO_BIN_EXE_canon"))
}

fn run_json(args: &[&str], expected_exit: i32) -> Value {
    let output = canon().args(args).output().expect("canon runs");
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "stderr={:?} stdout={}",
        output.stderr,
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).expect("JSON stdout")
}

fn init(temp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let registry = temp.path().join("registry");
    let session = temp.path().join("session");
    let rules = temp.path().join("rules.yaml");
    fs::write(&rules, RULES).expect("rules");
    run_json(
        &[
            "entity",
            "session",
            "init",
            "--goal",
            "explain acceptance",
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
        ],
        0,
    );
    (session, registry, rules)
}

fn write_jsonl(temp: &TempDir, name: &str, rows: &[Value]) -> PathBuf {
    let path = temp.path().join(name);
    let text = rows
        .iter()
        .map(|row| serde_json::to_string(row).expect("row JSON"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{text}\n")).expect("JSONL");
    path
}

fn observation(obs_id: &str, lineage: &str, surface: &str) -> Value {
    json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": {},
        "source": {"channel": "fixture", "id": "explain", "lineage": lineage}
    })
}

fn same_slot(left: &str, right: &str) -> Value {
    json!({
        "type": "same_slot",
        "left": left,
        "right": right,
        "basis": {
            "rule": "same loan and role",
            "left_value": "loan-7:sponsor",
            "right_value": "loan-7:sponsor",
            "steps": ["join:loan_id", "join:role"]
        },
        "source": {"channel": "agent", "id": "same-slot", "lineage": "fund-a"},
        "asserted_by": "agent:fixture"
    })
}

fn name_equivalent(left: &str, right: &str) -> Value {
    json!({
        "type": "name_equivalent",
        "left": left,
        "right": right,
        "basis": {
            "rule": "casefold",
            "left_value": "Alpha Borrower",
            "right_value": "Alpha Borrower LP",
            "steps": ["casefold"]
        },
        "source": {"channel": "script", "id": "name-equivalence", "lineage": "fund-b"},
        "asserted_by": "script:fixture"
    })
}

fn ingest(session: &Path, path: &Path) {
    run_json(
        &[
            "entity",
            "session",
            "ingest",
            session.to_str().expect("session path"),
            path.to_str().expect("input path"),
        ],
        0,
    );
}

fn assert_evidence(session: &Path, path: &Path) {
    run_json(
        &[
            "entity",
            "session",
            "assert",
            session.to_str().expect("session path"),
            path.to_str().expect("input path"),
        ],
        0,
    );
}

fn solve(session: &Path, rules: &Path) {
    run_json(
        &[
            "entity",
            "session",
            "solve",
            session.to_str().expect("session path"),
            "--rules",
            rules.to_str().expect("rules path"),
        ],
        0,
    );
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, path: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        let mut entries = fs::read_dir(path)
            .expect("read directory")
            .collect::<Result<Vec<_>, _>>()
            .expect("directory entries");
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            let child = entry.path();
            let relative = child
                .strip_prefix(root)
                .expect("relative path")
                .to_string_lossy()
                .into_owned();
            if child.is_dir() {
                visit(root, &child, out);
            } else {
                out.insert(relative, fs::read(child).expect("read file"));
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

const RELATIONSHIP_PROFILE: &str =
    include_str!("../scripts/entity_sessions/supplier_relationships.yaml");

fn explain_neighborhood(session: &Path, seed: &str, profile: &Path) -> Value {
    run_json(
        &[
            "session",
            "explain",
            session.to_str().unwrap(),
            seed,
            "--relationship-profile",
            profile.to_str().unwrap(),
        ],
        0,
    )["neighborhood"]
        .clone()
}

#[test]
fn a_newly_proved_neighbor_unlocks_a_candidate_only_while_the_proof_exists() {
    let temp = TempDir::new().unwrap();
    let (session, _, rules) = init(&temp);
    let profile = temp.path().join("relations.yaml");
    fs::write(
        &profile,
        r#"
max_posting_size: 10
max_paths: 20
discovery:
  expand_accepted_neighbors: true
  min_shared_neighbors: 2
  max_pair_checks: 20
  max_candidates: 10
  review_slots: 2
  overlap: jaccard
rules:
  - subject_kind: organisation
    relation: supplies
    direction: outgoing
    when: {context.role: supplier}
    neighbor: {kind: organisation, observation_id: context.link}
    time: {kind: instant, field: context.date}
"#,
    )
    .unwrap();
    let mut rows = Vec::new();
    for (side, name) in [("a", "Cedar"), ("b", "Northwind")] {
        for number in 0..2 {
            let link = format!("{side}-neighbor-{number}");
            rows.push(observation(&link, side, &format!("Buyer {side} {number}")));
            let mut row = observation(&format!("{side}-{number}"), side, name);
            row["context"] = json!({"date":"2025-01-01","role":"supplier","link":link});
            rows.push(row);
        }
    }
    ingest(&session, &write_jsonl(&temp, "rows.jsonl", &rows));
    let discover = || {
        run_json(
            &[
                "session",
                "solve",
                session.to_str().unwrap(),
                "--rules",
                rules.to_str().unwrap(),
                "--relationship-profile",
                profile.to_str().unwrap(),
            ],
            0,
        )
    };
    assert_eq!(discover()["relationship_discovery"]["eligible_pairs"], 0);
    for number in 0..2 {
        let a = format!("a-neighbor-{number}");
        let b = format!("b-neighbor-{number}");
        let file = write_jsonl(
            &temp,
            &format!("bridge-{number}.jsonl"),
            &[same_slot(&a, &b), name_equivalent(&a, &b)],
        );
        assert_evidence(&session, &file);
    }
    let result = discover();
    assert_eq!(
        result["relationship_discovery"]["eligible_pairs"], 1,
        "{result}"
    );
    assert_eq!(result["summary"]["accepted_tier_b"], 2);
    let candidates = run_json(
        &[
            "session",
            "frontier",
            session.to_str().unwrap(),
            "--include-candidates",
        ],
        0,
    );
    let paths = &candidates["discovery"]["candidates"][0]["basis"]["paths"];
    assert_eq!(
        paths[0]["binding_proof"]["evidence_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let veto = json!({
        "type":"distinct","left":"a-neighbor-0","right":"b-neighbor-0",
        "basis":{"rule":"different registrations","left_value":"X","right_value":"Y","steps":["compare"],"authority":"reviewed"},
        "source":{"channel":"review","id":"different-registers"},"asserted_by":"human:reviewer"
    });
    assert_evidence(&session, &write_jsonl(&temp, "veto.jsonl", &[veto]));
    assert_eq!(discover()["relationship_discovery"]["eligible_pairs"], 0);
}

#[test]
fn relationship_only_discovery_is_bounded_dated_and_review_only() {
    let temp = TempDir::new().unwrap();
    let (session, registry, rules) = init(&temp);
    let registry_path = registry.to_str().unwrap();
    for (key, alternative) in [
        ("RED-7", "LOCAL-A"),
        ("BLUE-8", "LOCAL-B"),
        ("HUB", "HUB-2"),
    ] {
        let id = run_json(
            &[
                "registry",
                "mint",
                "--registry",
                registry_path,
                "--canonical-type",
                "organisation",
                "--with-alias",
                &format!("aliases.json={key}:CUSTOMER_KEY"),
                "--scope",
                "dataset=buyer-book",
                "--scope",
                "jurisdiction=US",
            ],
            0,
        )["canonical_id"]
            .as_str()
            .unwrap()
            .to_string();
        run_json(
            &[
                "registry",
                "add-entry",
                "--registry",
                registry_path,
                "--alias-file",
                "aliases.json",
                "--canonical-id",
                &id,
                "--input",
                alternative,
                "--rule-id",
                "CUSTOMER_KEY",
                "--scope",
                "dataset=buyer-book",
                "--scope",
                "jurisdiction=US",
            ],
            0,
        );
    }
    let row = |id: &str, surface: &str, key: &str, date: &str, flow: &str| {
        json!({
            "obs_id": id, "entity_type": "organisation", "surface": surface,
            "context": {"role":"supplier","flow":flow,"customer_key":key,"customer_directory":"buyer-book",
                        "customer_jurisdiction":"US","filing_date":date},
            "source": {"channel":"file","id":id,"ancestry":{"status":"known","origin_source_ids":[format!("source-{id}")]}}
        })
    };
    let mut rows = Vec::new();
    for (name, label, keys, date, flow) in [
        (
            "Red Cedar Supply",
            "left",
            ["RED-7", "BLUE-8"],
            "2025-01-03",
            "out",
        ),
        (
            "Northwind Trading",
            "right",
            ["LOCAL-A", "LOCAL-B"],
            "2025-01-03",
            "out",
        ),
        (
            "Another Vendor",
            "disjoint",
            ["LOCAL-A", "LOCAL-B"],
            "2025-03-01",
            "out",
        ),
        (
            "Reverse Partner",
            "reverse",
            ["LOCAL-A", "LOCAL-B"],
            "2025-01-03",
            "in",
        ),
    ] {
        for (n, key) in keys.into_iter().enumerate() {
            rows.push(row(&format!("{label}-{n}"), name, key, date, flow));
        }
    }
    rows.push(row(
        "left-repeat",
        "Red Cedar Supply",
        "RED-7",
        "2025-01-03",
        "out",
    ));
    for n in 0..12 {
        rows.push(row(
            &format!("hub-{n}"),
            &format!("Hub Vendor {n}"),
            "HUB",
            "2025-01-03",
            "out",
        ));
    }
    let data = write_jsonl(&temp, "graph-links.jsonl", &rows);
    ingest(&session, &data);
    let normal = |session: &Path| {
        run_json(
            &[
                "session",
                "solve",
                session.to_str().unwrap(),
                "--rules",
                rules.to_str().unwrap(),
            ],
            0,
        )
    };
    let frontier = |session: &Path| {
        run_json(
            &[
                "session",
                "frontier",
                session.to_str().unwrap(),
                "--include-candidates",
                "--limit",
                "1",
            ],
            0,
        )
    };
    let baseline = normal(&session);
    assert_eq!(frontier(&session)["discovery"]["eligible_pairs"], 0);
    let profile = temp.path().join("graph.yaml");
    let outgoing = RELATIONSHIP_PROFILE
        .replace("max_posting_size: 20", "max_posting_size: 10")
        .replace(
            "when: {context.role: supplier}",
            "when: {context.role: supplier, context.flow: out}",
        );
    let incoming = outgoing
        .split_once("rules:\n")
        .unwrap()
        .1
        .replace("direction: outgoing", "direction: incoming")
        .replace("context.flow: out", "context.flow: in");
    let profile_text = format!("{outgoing}{incoming}");
    fs::write(&profile, &profile_text).unwrap();
    let discover = |session: &Path| {
        run_json(
            &[
                "session",
                "solve",
                session.to_str().unwrap(),
                "--rules",
                rules.to_str().unwrap(),
                "--relationship-profile",
                profile.to_str().unwrap(),
            ],
            0,
        )
    };
    let graph = discover(&session);
    assert_eq!(graph["clusters"], baseline["clusters"]);
    assert_eq!(graph["relationship_discovery"]["suppressed_postings"], 1);
    assert_eq!(graph["relationship_discovery"]["eligible_pairs"], 1);
    let result = frontier(&session);
    let pair = &result["discovery"]["candidates"][0];
    assert_eq!(
        pair["surfaces"],
        json!(["Red Cedar Supply", "Northwind Trading"])
    );
    assert_eq!(pair["basis"]["method"], "relationship_overlap");
    assert_eq!(pair["basis"]["shared_neighbors"], 2);
    assert_eq!(pair["score_units"], 10_000);
    assert_eq!(pair["missing"], "needs_independent_corroboration");
    let witness_observation = pair["basis"]["paths"][0]["observation_ids"][0]
        .as_str()
        .unwrap();
    let explanation = explain_neighborhood(&session, witness_observation, &profile);
    let witness = &explanation["paths"][0]["witness_id"];
    assert!(
        pair["basis"]["paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path["witness_ids"].as_array().unwrap().contains(witness))
    );

    fs::write(
        &profile,
        profile_text.replace("max_pair_checks: 2000", "max_pair_checks: 1"),
    )
    .unwrap();
    let bounded = discover(&session);
    assert_eq!(bounded["relationship_discovery"]["pair_checks"], 1);
    assert_eq!(
        bounded["relationship_discovery"]["work_limit_reached"],
        true
    );
    assert_eq!(bounded["relationship_discovery"]["eligible_pairs"], 0);
    fs::write(&profile, &profile_text).unwrap();
    let other = temp.path().join("reordered-session");
    run_json(
        &[
            "session",
            "init",
            "--goal",
            "relationship order check",
            "--registry",
            registry_path,
            "--work-dir",
            other.to_str().unwrap(),
        ],
        0,
    );
    let mut reordered = rows.clone();
    reordered.reverse();
    ingest(
        &other,
        &write_jsonl(&temp, "graph-reordered.jsonl", &reordered),
    );
    let graph_reordered = discover(&other);
    assert_eq!(
        graph_reordered["relationship_discovery"],
        graph["relationship_discovery"]
    );
    let other_pair = &frontier(&other)["discovery"]["candidates"][0];
    assert_eq!(other_pair["frontier_id"], pair["frontier_id"]);
    assert_eq!(other_pair["basis"], pair["basis"]);

    let mut name_only = name_equivalent("hub-0", "hub-1");
    name_only["type"] = json!("name_similar");
    name_only["basis"]["score_units"] = json!(10_000);
    assert_evidence(
        &session,
        &write_jsonl(&temp, "graph-name-queue.jsonl", &[name_only]),
    );
    normal(&session);
    assert_eq!(
        frontier(&session)["discovery"]["candidates"][0]["endpoints"],
        json!(["hub-0", "hub-1"])
    );
    discover(&session);
    assert_eq!(
        frontier(&session)["discovery"]["candidates"][0]["frontier_id"],
        pair["frontier_id"]
    );
    let neighbor = pair["basis"]["paths"][0]["neighbor"]["canonical_id"]
        .as_str()
        .unwrap();
    run_json(
        &[
            "registry",
            "add-entry",
            "--registry",
            registry_path,
            "--alias-file",
            "aliases.json",
            "--canonical-id",
            neighbor,
            "--input",
            "ANOTHER-SCOPED-ALIAS",
            "--rule-id",
            "CUSTOMER_KEY",
            "--scope",
            "dataset=buyer-book",
            "--scope",
            "jurisdiction=US",
        ],
        0,
    );
    let stale = run_json(
        &[
            "session",
            "frontier",
            session.to_str().unwrap(),
            "--include-candidates",
        ],
        2,
    );
    assert_eq!(
        stale["refusal"]["detail"]["stale_reasons"],
        json!(["registry_snapshot"])
    );
    discover(&session);
    assert_eq!(
        frontier(&session)["discovery"]["candidates"][0]["frontier_id"],
        pair["frontier_id"]
    );
    let distinct = json!({
        "type":"distinct", "left":"left-1", "right":"right-1",
        "basis":{"rule":"different registrations", "left_value":"X", "right_value":"Y", "steps":["compare"], "authority":"reviewed"},
        "source":{"channel":"review","id":"different-registers"}, "asserted_by":"human:reviewer"
    });
    let veto = write_jsonl(&temp, "graph-veto.jsonl", &[distinct]);
    assert_evidence(&session, &veto);
    assert_eq!(
        discover(&session)["relationship_discovery"]["eligible_pairs"],
        0
    );
    assert_eq!(
        frontier(&session)["discovery"]["candidates"][0]["endpoints"],
        json!(["hub-0", "hub-1"])
    );
    let without_graph = normal(&session);
    assert!(without_graph.get("relationship_discovery").is_none());
}

#[test]
fn relationship_profile_binds_scoped_keys_and_preserves_each_observed_instant() {
    let temp = TempDir::new().unwrap();
    let (session, registry, rules) = init(&temp);
    let registry_path = registry.to_str().unwrap();
    let mint = |directory: &str| {
        run_json(
            &[
                "registry",
                "mint",
                "--registry",
                registry_path,
                "--canonical-type",
                "organisation",
                "--with-alias",
                "aliases.json=LOCAL-7:CUSTOMER_KEY",
                "--scope",
                &format!("dataset={directory}"),
                "--scope",
                "jurisdiction=US",
            ],
            0,
        )["canonical_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let north = mint("buyer-book");
    let south = mint("other-book");
    run_json(
        &[
            "registry",
            "add-entry",
            "--registry",
            registry_path,
            "--alias-file",
            "aliases.json",
            "--canonical-id",
            &north,
            "--input",
            "LEGACY-7",
            "--rule-id",
            "CUSTOMER_KEY",
            "--scope",
            "dataset=buyer-book",
            "--scope",
            "jurisdiction=US",
        ],
        0,
    );
    let project = |id: &str, key: &str, name: &str, directory: &str, date: &str, origin: &str| {
        json!({
            "obs_id": id, "entity_type": "organisation", "surface": "Red Cedar Supply",
            "context": {"role":"supplier", "customer_name":name, "customer_key":key,
                        "customer_directory":directory, "customer_jurisdiction":"US", "filing_date":date},
            "source": {"channel":"file", "id":id, "ancestry":{"status":"known","origin_source_ids":[origin]}},
        })
    };
    let mut absent = project(
        "absent",
        "MISSING",
        "Unregistered",
        "buyer-book",
        "2025-01-03",
        "other-origin",
    );
    absent["context"]["customer_obs_id"] = json!("unbound-row");
    let mut missing_scope = project(
        "missing-scope",
        "LOCAL-7",
        "Maple Stores",
        "buyer-book",
        "",
        "buyer-register",
    );
    missing_scope["context"]
        .as_object_mut()
        .unwrap()
        .remove("customer_jurisdiction");
    let mut restricted = project(
        "restricted",
        "LOCAL-7",
        "Internal Customer",
        "buyer-book",
        "",
        "private-register",
    );
    restricted["source"]["sensitivity"] = json!("restricted");
    let mut restricted_ref = project(
        "restricted-ref",
        "LOCAL-7",
        "Sensitive customer name",
        "buyer-book",
        "",
        "buyer-register",
    );
    restricted_ref["context"]["customer_obs_id"] = json!("restricted");
    let mut buyer = project(
        "buyer",
        "LOCAL-7",
        "Maple Shops",
        "other-book",
        "",
        "purchase-contract",
    );
    buyer["context"]["role"] = json!("buyer");
    buyer["context"]["contract_start"] = json!("2025-03-01");
    buyer["context"]["contract_end"] = json!("2025-04-01");
    let mut conflicting = project(
        "conflicting",
        "LOCAL-7",
        "Maple Stores",
        "buyer-book",
        "",
        "buyer-register",
    );
    conflicting["context"]["customer_obs_id"] = json!("other-customer");
    let mut other_customer = observation("other-customer", "supplier-filing", "Maple Shops");
    other_customer["context"]["canonical_id"] = json!(south);
    let rows = [
        project(
            "january",
            "LOCAL-7",
            "Maple Stores",
            "buyer-book",
            "2025-01-03",
            "buyer-register",
        ),
        project(
            "march",
            "LEGACY-7",
            "Maple Retail",
            "buyer-book",
            "2025-03-07",
            "supplier-filing",
        ),
        project(
            "april",
            "LOCAL-7",
            "Maple Shops",
            "other-book",
            "2025-04-08",
            "supplier-filing",
        ),
        absent,
        missing_scope,
        restricted,
        restricted_ref,
        buyer,
        conflicting,
        other_customer,
        observation("unbound-row", "another-source", "Unregistered"),
    ];
    let data = write_jsonl(&temp, "witnesses.jsonl", &rows);
    ingest(&session, &data);
    solve(&session, &rules);
    let profile = temp.path().join("supplier_relationships.yaml");
    fs::write(&profile, RELATIONSHIP_PROFILE).unwrap();
    let registry_before = tree(&registry);
    let session_before = tree(&session);
    let neighborhood = explain_neighborhood(&session, "surface:Red Cedar Supply", &profile);
    assert_eq!(neighborhood["restricted_observations"], 1, "{neighborhood}");
    let paths = neighborhood["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 7, "{neighborhood}");
    let path = |id: &str| {
        paths
            .iter()
            .find(|path| path["observation_id"] == id)
            .unwrap()
    };
    assert_eq!(
        path("january")["neighbor"]["canonical"]["canonical_id"],
        north
    );
    assert_eq!(
        path("march")["neighbor"]["canonical"]["canonical_id"],
        north
    );
    assert_eq!(
        path("april")["neighbor"]["canonical"]["canonical_id"],
        south
    );
    assert_ne!(path("january")["witness_id"], path("march")["witness_id"]);
    assert_eq!(
        path("january")["validity"],
        json!({"kind":"instant","at":"2025-01-03"})
    );
    assert_eq!(
        path("march")["validity"],
        json!({"kind":"instant","at":"2025-03-07"})
    );
    assert_eq!(
        path("march")["provenance"]["ancestry"]["origin_source_ids"],
        json!(["supplier-filing"])
    );
    assert_eq!(path("april")["direction"], "outgoing");
    assert_eq!(path("april")["role"], "supplier");
    assert_eq!(path("absent")["neighbor"]["status"], "absent");
    assert_eq!(path("absent")["neighbor"]["observation_id"], "unbound-row");
    assert_eq!(path("missing-scope")["neighbor"]["status"], "missing_scope");
    assert_eq!(path("missing-scope")["validity"]["kind"], "unknown");
    assert_eq!(path("conflicting")["neighbor"]["status"], "contradicted");
    assert!(path("conflicting")["neighbor"].get("canonical").is_none());
    assert_eq!(
        path("restricted-ref")["neighbor"],
        json!({"kind":"organisation","status":"restricted"})
    );
    assert_eq!(
        explain_neighborhood(&session, "surface:Red Cedar Supply", &profile),
        neighborhood
    );
    assert_eq!(tree(&registry), registry_before);
    assert_eq!(tree(&session), session_before);

    let shuffled = temp.path().join("shuffled");
    run_json(
        &[
            "session",
            "init",
            "--goal",
            "shuffled relationship inspection",
            "--registry",
            registry_path,
            "--work-dir",
            shuffled.to_str().unwrap(),
        ],
        0,
    );
    let reversed = rows.into_iter().rev().collect::<Vec<_>>();
    ingest(&shuffled, &write_jsonl(&temp, "shuffled.jsonl", &reversed));
    solve(&shuffled, &rules);
    assert_eq!(
        explain_neighborhood(&shuffled, "surface:Red Cedar Supply", &profile)["paths"],
        neighborhood["paths"]
    );

    let duplicate = RELATIONSHIP_PROFILE.split_once("\nrules:\n").unwrap().1;
    fs::write(&profile, format!("{RELATIONSHIP_PROFILE}\n{duplicate}")).unwrap();
    assert_eq!(
        explain_neighborhood(&session, "surface:Red Cedar Supply", &profile),
        neighborhood
    );

    let buyer_rule = duplicate
        .replace("direction: outgoing", "direction: incoming")
        .replace("role: supplier", "role: buyer")
        .replace(
            "kind: instant, field: context.filing_date",
            "kind: interval, start: context.contract_start, end: context.contract_end",
        );
    fs::write(&profile, format!("{RELATIONSHIP_PROFILE}\n{buyer_rule}")).unwrap();
    let buyer = explain_neighborhood(&session, "buyer", &profile);
    let buyer_path = &buyer["paths"][0];
    assert_eq!(buyer_path["role"], "buyer", "{buyer}");
    assert_eq!(buyer_path["direction"], "incoming");
    assert_eq!(buyer_path["validity"]["kind"], "interval");
    assert_eq!(buyer_path["validity"]["interval"]["start_at"], "2025-03-01");
    assert_eq!(buyer_path["validity"]["interval"]["end_at"], "2025-04-01");

    fs::write(
        &profile,
        RELATIONSHIP_PROFILE.replace("max_posting_size: 20", "max_posting_size: 1"),
    )
    .unwrap();
    let bounded = explain_neighborhood(&session, "surface:Red Cedar Supply", &profile);
    assert_eq!(bounded["oversized_postings"], 1);
    assert_eq!(bounded["paths_omitted_by_degree"], 2);
    assert_eq!(bounded["paths"].as_array().unwrap().len(), 5);

    let _ = mint("new-directory");
    let stale = run_json(
        &[
            "session",
            "explain",
            session.to_str().unwrap(),
            "january",
            "--relationship-profile",
            profile.to_str().unwrap(),
        ],
        2,
    );
    assert!(
        stale["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("current registry snapshots")
    );
    fs::write(&profile, RELATIONSHIP_PROFILE).unwrap();
    solve(&session, &rules);
    let repinned = explain_neighborhood(&session, "january", &profile);
    let new_path = &repinned["paths"][0];
    assert_eq!(new_path["witness_id"], path("january")["witness_id"]);
    assert_ne!(
        new_path["neighbor"]["canonical"]["snapshot_hash"],
        path("january")["neighbor"]["canonical"]["snapshot_hash"]
    );
}

#[test]
fn relationship_inspection_abstains_on_an_ambiguous_scoped_key_and_a_superseded_id() {
    let temp = TempDir::new().unwrap();
    let (session, registry, rules) = init(&temp);
    let path = registry.to_str().unwrap();
    let mint = |alias: &str| {
        run_json(
            &[
                "registry",
                "mint",
                "--registry",
                path,
                "--canonical-type",
                "organisation",
                "--with-alias",
                alias,
            ],
            0,
        )["canonical_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let old = mint("aliases.json=Old Customer:REVIEWED");
    let current = mint("aliases.json=Current Customer:REVIEWED");
    let another = mint("aliases.json=Another Customer:REVIEWED");
    let correction = write_jsonl(
        &temp,
        "correction.jsonl",
        &[json!({
            "op":"supersede", "superseded":old, "successor":current, "succession":"merged_into",
            "effective_date":"2025-03-02", "inputs":[], "reviewer":"human:fixture",
            "evidence_ids":["evidence:blake3:aaaa"], "reason":"reviewed merger",
            "source":{"channel":"filing","id":"merger-fixture"}
        })],
    );
    run_json(
        &[
            "registry",
            "correct",
            "--registry",
            path,
            "--from",
            correction.to_str().unwrap(),
            "--bump",
            "patch",
        ],
        0,
    );
    // An older registry can contain two competing entries for the same
    // qualified lookup. Relationship binding must inspect both.
    let alias_path = registry.join("aliases.json");
    let mut aliases: Vec<Value> = serde_json::from_slice(&fs::read(&alias_path).unwrap()).unwrap();
    for id in [&current, &another] {
        aliases.push(json!({
            "input":"SHARED", "canonical_id":id, "canonical_type":"organisation", "rule_id":"CUSTOMER_KEY",
            "scope":{"dimensions":[
                {"dimension":{"kind":"core","dimension":"dataset"},"binding":{"binding":"exact","value":"buyer-book"}},
                {"dimension":{"kind":"core","dimension":"jurisdiction"},"binding":{"binding":"exact","value":"US"}}
            ]}
        }));
    }
    fs::write(&alias_path, serde_json::to_vec_pretty(&aliases).unwrap()).unwrap();
    let metadata_path = registry.join("registry.json");
    let mut metadata: Value = serde_json::from_slice(&fs::read(&metadata_path).unwrap()).unwrap();
    metadata["entry_count"] = json!(aliases.len());
    fs::write(metadata_path, serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();

    let mut row = observation("a", "filing", "Red Cedar Supply");
    row["context"] = json!({"role":"supplier", "customer_key":"SHARED", "customer_directory":"buyer-book",
                            "customer_jurisdiction":"US", "customer_canonical_id":old});
    ingest(&session, &write_jsonl(&temp, "customer.jsonl", &[row]));
    solve(&session, &rules);
    let profile = temp.path().join("supplier_relationships.yaml");
    fs::write(&profile, RELATIONSHIP_PROFILE).unwrap();
    let ambiguous = explain_neighborhood(&session, "a", &profile);
    assert_eq!(ambiguous["paths"][0]["neighbor"]["status"], "ambiguous");
    assert!(ambiguous["paths"][0]["neighbor"].get("canonical").is_none());
    fs::write(
        &profile,
        r#"max_posting_size: 20
max_paths: 100
rules:
  - subject_kind: organisation
    relation: supplied_by
    direction: incoming
    neighbor:
      kind: organisation
      binding: {mode: canonical_id, field: context.customer_canonical_id}
"#,
    )
    .unwrap();
    let superseded = explain_neighborhood(&session, "a", &profile);
    assert_eq!(superseded["paths"][0]["direction"], "incoming");
    assert_eq!(superseded["paths"][0]["neighbor"]["status"], "superseded");
    assert!(
        superseded["paths"][0]["neighbor"]
            .get("canonical")
            .is_none()
    );
}

#[test]
fn relationship_inspection_follows_typed_relation_direction_before_and_after_commit() {
    let temp = TempDir::new().unwrap();
    let (session, registry, rules) = init(&temp);
    let registry_path = registry.to_str().unwrap();
    let register = |name: &str| {
        run_json(
            &[
                "registry",
                "mint",
                "--registry",
                registry_path,
                "--canonical-type",
                "organisation",
                "--with-alias",
                &format!("aliases.json={name}:REVIEWED"),
            ],
            0,
        )["canonical_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let parent = register("Maple Group");
    let child = register("Cedar Operations");
    let mut parent_row = observation("p", "register", "Maple Group");
    parent_row["context"]["canonical_id"] = json!(parent);
    let mut child_row = observation("c", "filing", "Cedar Operations");
    child_row["context"]["canonical_id"] = json!(child);
    let observation_path = write_jsonl(
        &temp,
        "entities.jsonl",
        &[parent_row.clone(), child_row.clone()],
    );
    ingest(&session, &observation_path);
    let assertions = write_jsonl(
        &temp,
        "subsidiary.jsonl",
        &[json!({
            "type":"related", "left":"p", "right":"c",
            "basis":{"relation":"subsidiary_of","subject":"c","valid_time":{
                "start_at":"2026-03-01T00:00:00Z","start_bound":"inclusive",
                "end_at":"2026-05-01T00:00:00Z","end_bound":"exclusive"
            }},
            "source":{"channel":"file","id":"ownership-filing","lineage":"filing"},
            "asserted_by":"agent:fixture"
        })],
    );
    assert_evidence(&session, &assertions);
    solve(&session, &rules);
    let profile = temp.path().join("supplier_relationships.yaml");
    fs::write(&profile, RELATIONSHIP_PROFILE).unwrap();
    for (id, direction, neighbor) in [("c", "outgoing", &parent), ("p", "incoming", &child)] {
        let neighborhood = explain_neighborhood(&session, id, &profile);
        assert_eq!(
            neighborhood["paths"].as_array().unwrap().len(),
            1,
            "{neighborhood}"
        );
        let path = &neighborhood["paths"][0];
        assert_eq!(path["relation"], "subsidiary_of");
        assert_eq!(path["direction"], direction);
        assert_eq!(
            path["neighbor"]["canonical"]["canonical_id"],
            neighbor.as_str()
        );
        assert_eq!(path["validity"]["kind"], "interval");
        assert_eq!(path["validity"]["interval"]["end_bound"], "exclusive");
        assert!(path["provenance"]["evidence_id"].is_string());
    }

    let commit = run_json(
        &[
            "session",
            "commit",
            session.to_str().unwrap(),
            "--bump",
            "patch",
        ],
        0,
    );
    assert_eq!(commit["relations_written"], 1, "{commit}");
    let relation_bytes = fs::read(registry.join("relations.jsonl")).unwrap();
    let later = temp.path().join("later");
    run_json(
        &[
            "session",
            "init",
            "--goal",
            "later relationship inspection",
            "--registry",
            registry_path,
            "--work-dir",
            later.to_str().unwrap(),
        ],
        0,
    );
    parent_row["surface"] = json!("Maple Grp");
    let reverse = write_jsonl(&temp, "reversed.jsonl", &[child_row, parent_row]);
    ingest(&later, &reverse);
    solve(&later, &rules);
    let neighborhood = explain_neighborhood(&later, "p", &profile);
    assert_eq!(
        neighborhood["paths"].as_array().unwrap().len(),
        1,
        "{neighborhood}"
    );
    let path = &neighborhood["paths"][0];
    assert_eq!(path["relation"], "subsidiary_of");
    assert_eq!(path["direction"], "incoming");
    assert_eq!(path["neighbor"]["canonical"]["canonical_id"], child);
    assert_eq!(path["subject"]["canonical_id"], parent);
    assert!(path["provenance"]["relation_id"].is_string());
    assert_eq!(path["validity"]["kind"], "interval");
    assert_eq!(
        path["validity"]["interval"]["end_at"],
        "2026-05-01T00:00:00Z"
    );
    assert_eq!(
        fs::read(registry.join("relations.jsonl")).unwrap(),
        relation_bytes
    );
    let seed = temp.path().join("edges.csv");
    let schema = temp.path().join("edges.yml");
    let export = |out: &Path, parquet: bool, exit| {
        let mut args = vec![
            "registry",
            "export",
            "--registry",
            registry_path,
            "--format",
            "relations-seed",
            "--out",
            out.to_str().unwrap(),
            "--schema-out",
            schema.to_str().unwrap(),
            "--json",
        ];
        if parquet {
            args.push("--parquet");
        }
        run_json(&args, exit)
    };
    let before = tree(&registry);
    let report = export(&seed, false, 0);
    assert_eq!(report["relations"]["facts"], 1);
    let csv = fs::read(&seed).unwrap();
    let mut reader = csv::Reader::from_reader(csv.as_slice());
    let header = reader.headers().unwrap().clone();
    let row = reader.records().next().unwrap().unwrap();
    let col = |name: &str| &row[header.iter().position(|s| s == name).unwrap()];
    assert_eq!(col("subject_id"), child);
    assert_eq!(col("object_id"), parent);
    assert_eq!(col("relation"), "subsidiary_of");
    assert!(!col("closure_hash").is_empty());
    assert!(!col("outcome_ref").is_empty());
    assert_eq!(export(&seed, false, 0), report);
    assert_eq!(fs::read(&seed).unwrap(), csv);
    let parquet = temp.path().join("edges.parquet");
    export(&parquet, true, 0);
    let bytes = fs::read(&parquet).unwrap();
    export(&parquet, true, 0);
    assert_eq!(fs::read(&parquet).unwrap(), bytes);
    assert!(
        fs::read_to_string(&schema)
            .unwrap()
            .contains("name: relation_id")
    );
    assert_eq!(tree(&registry), before);

    // Exercise the repair path using the actual committed fact and its closure.
    let mut fact: canon::temporal::relation::DirectedRelationFact =
        serde_json::from_slice(&relation_bytes).unwrap();
    fact.object = fact.subject.clone();
    fact = canon::temporal::relation::finalize_relation(fact).unwrap();
    let loop_id = fact.relation_id.clone();
    let path = registry.join("relations.jsonl");
    fs::write(
        &path,
        format!(
            "{}{}\n",
            String::from_utf8(relation_bytes.clone()).unwrap(),
            serde_json::to_string(&fact).unwrap()
        ),
    )
    .unwrap();
    let bad = tree(&registry);
    let err = export(&seed, false, 2);
    assert_eq!(
        err["refusal"]["detail"]["reason"], "relation_self_loop",
        "{err}"
    );
    assert_eq!(fs::read(&seed).unwrap(), csv);
    let repair = write_jsonl(
        &temp,
        "repair.jsonl",
        &[
            json!({"op":"repair_relation_loops","relation_ids":[loop_id],
        "reviewer":"human:reviewer","evidence_ids":["evidence:blake3:aaaa"],"reason":"collapsed endpoints"}),
        ],
    );
    let correct = |preview: bool| {
        let hash = canon::registry::registry_identity(&registry)
            .unwrap()
            .content_hash;
        let mut args = vec![
            "registry",
            "correct",
            "--registry",
            registry_path,
            "--from",
            repair.to_str().unwrap(),
            "--expect-base",
            &hash,
            "--bump",
            "patch",
            "--json",
        ];
        if preview {
            args.push("--dry-run");
        }
        run_json(&args, 0)
    };
    let preview = correct(true);
    assert_eq!(tree(&registry), bad);
    assert_eq!(
        preview["corrections"][0]["details"]["removed_relations"][0]["fact"]["relation_id"],
        loop_id
    );
    assert_eq!(correct(false)["corrections"], preview["corrections"]);
    assert_eq!(fs::read(&path).unwrap(), relation_bytes);
    assert_eq!(correct(false)["outcome"], "already_applied");
    assert_eq!(export(&seed, false, 0)["relations"]["facts"], 1);

    // Keep the same work and review budgets across all three runs. The
    // The interval comes from the original assertion and committed closure.
    let closures = temp.path().join("closures");
    run_json(
        &[
            "session",
            "export",
            session.to_str().unwrap(),
            "--format",
            "evidence-closure",
            "--out",
            closures.to_str().unwrap(),
        ],
        0,
    );
    let common = register("Independent Directory");
    let dated: canon::temporal::relation::DirectedRelationFact =
        serde_json::from_slice(&relation_bytes).unwrap();
    let graph = temp.path().join("graph");
    run_json(
        &[
            "session",
            "init",
            "--goal",
            "bridge",
            "--registry",
            registry_path,
            "--work-dir",
            graph.to_str().unwrap(),
        ],
        0,
    );
    let mut rows = Vec::new();
    for (id, surface, neighbor) in [
        ("a", "East Coast", &child),
        ("b", "West Coast", &parent),
        ("c", "East Coast", &common),
        ("d", "West Coast", &common),
    ] {
        let mut row = observation(id, id, surface);
        row["context"] = json!({"counterparty":neighbor,"when":"2026-04-01T00:00:00Z"});
        rows.push(row);
    }
    let obs = write_jsonl(&temp, "bridge.jsonl", &rows);
    ingest(&graph, &obs);
    let direct = r#"max_posting_size: 20
max_paths: 100
discovery:
  max_pair_checks: 2000
  max_candidates: 50
  review_slots: 10
  min_shared_neighbors: 2
  overlap: jaccard
rules:
  - subject_kind: organisation
    relation: reports_to
    direction: outgoing
    neighbor:
      kind: organisation
      binding: {mode: canonical_id, field: context.counterparty}
    time: {kind: instant, field: context.when}
"#;
    let probe = |config: &str| {
        fs::write(&profile, config).unwrap();
        run_json(
            &[
                "session",
                "solve",
                graph.to_str().unwrap(),
                "--rules",
                rules.to_str().unwrap(),
                "--relationship-profile",
                profile.to_str().unwrap(),
            ],
            0,
        )
    };
    let baseline = probe(direct);
    assert_eq!(baseline["relationship_discovery"]["eligible_pairs"], 0);
    let expanded = direct.replace(
        "discovery:",
        "discovery:\n  bridge: {relation: subsidiary_of, direction: outgoing, closures: closures}",
    );
    let unavailable = probe(&expanded.replace("closures: closures", "closures: missing"));
    assert_eq!(unavailable["relationship_discovery"]["eligible_pairs"], 0);
    let graph_solve = probe(&expanded);
    assert_eq!(graph_solve["clusters"], baseline["clusters"]);
    assert_eq!(
        graph_solve["relationship_discovery"]["eligible_pairs"], 1,
        "{graph_solve}"
    );
    let neighborhood = explain_neighborhood(&graph, "a", &profile);
    let bridge = neighborhood["paths"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|w| w["provenance"].get("bridge"))
        .unwrap();
    assert_eq!(bridge["relation_id"], dated.relation_id);
    assert_eq!(bridge["closure_hash"], col("closure_hash"));
    assert_eq!(bridge["outcome_ref"], col("outcome_ref"));
    let mut altered = dated.clone();
    altered.valid_time.end_bound = canon::temporal::relation::IntervalBoundary::Inclusive;
    let altered = canon::temporal::relation::finalize_relation(altered).unwrap();
    fs::write(
        &path,
        format!("{}\n", serde_json::to_string(&altered).unwrap()),
    )
    .unwrap();
    assert_eq!(
        probe(&expanded)["relationship_discovery"]["eligible_pairs"],
        0
    );
    fs::write(&path, &relation_bytes).unwrap();
    assert_eq!(
        probe(&expanded)["relationship_discovery"]["eligible_pairs"],
        1
    );
    fs::write(&path, "").unwrap();
    assert_eq!(
        probe(&expanded)["relationship_discovery"]["eligible_pairs"],
        0
    );
}

#[test]
fn explain_projects_recorded_edges_and_next_evidence() {
    let temp = TempDir::new().expect("tempdir");
    let (session, _registry, rules) = init(&temp);
    let observations = write_jsonl(
        &temp,
        "observations.jsonl",
        &[
            observation("r8", "fund-a", "Alpha Borrower"),
            observation("r9", "fund-b", "Alpha Borrower LP"),
        ],
    );
    ingest(&session, &observations);
    let first_evidence = write_jsonl(&temp, "same-slot.jsonl", &[same_slot("r8", "r9")]);
    assert_evidence(&session, &first_evidence);
    solve(&session, &rules);

    let first = run_json(
        &[
            "entity",
            "session",
            "explain",
            session.to_str().expect("session path"),
            "r8",
        ],
        0,
    );
    assert_eq!(first["version"], "canon.entity.session.explain.v1");
    assert_eq!(first["target"]["kind"], "obs_id");
    assert_eq!(first["node"]["surface"], "Alpha Borrower");
    // Below-threshold edges are kept as review evidence, while the solver
    // retains each node as its own standalone cluster until the edge is
    // promotable.
    assert_eq!(first["cluster"]["outcome"], "standalone");
    assert!(first["cluster"]["tier"].is_null());
    assert_eq!(first["edges"][0]["evidence"][0]["type"], "same_slot");
    assert_eq!(first["edges"][0]["tier"], "C");
    assert_eq!(first["to_move_up"][0]["needs"], "second_evidence_type");
    assert_eq!(
        first["to_move_up"][0]["edge"],
        "Alpha Borrower <> Alpha Borrower LP"
    );

    let second_evidence = write_jsonl(
        &temp,
        "name-equivalent.jsonl",
        &[name_equivalent("r8", "r9")],
    );
    assert_evidence(&session, &second_evidence);
    solve(&session, &rules);
    let second = run_json(
        &[
            "entity",
            "session",
            "explain",
            session.to_str().expect("session path"),
            "surface:Alpha Borrower",
        ],
        0,
    );
    assert_eq!(second["cluster"]["tier"], "B");
    assert_eq!(second["edges"][0]["tier"], "B");
    let evidence = second["edges"][0]["evidence"]
        .as_array()
        .expect("edge evidence");
    assert_eq!(evidence.len(), 2);
    assert!(evidence.iter().any(|row| row["type"] == "same_slot"));
    assert!(evidence.iter().any(|row| row["type"] == "name_equivalent"));
    assert!(evidence.iter().all(|row| row["lineages"].is_array()));
}

#[test]
fn what_if_reports_a_tier_change_without_touching_session_files() {
    let temp = TempDir::new().expect("tempdir");
    let (session, _registry, rules) = init(&temp);
    let observations = write_jsonl(
        &temp,
        "observations.jsonl",
        &[
            observation("r8", "fund-a", "Alpha Borrower"),
            observation("r9", "fund-b", "Alpha Borrower LP"),
        ],
    );
    ingest(&session, &observations);
    let first_evidence = write_jsonl(&temp, "same-slot.jsonl", &[same_slot("r8", "r9")]);
    assert_evidence(&session, &first_evidence);
    solve(&session, &rules);
    let extra = write_jsonl(&temp, "what-if.jsonl", &[name_equivalent("r8", "r9")]);
    let before = tree(&session);
    let result = run_json(
        &[
            "entity",
            "session",
            "solve",
            session.to_str().expect("session path"),
            "--rules",
            rules.to_str().expect("rules path"),
            "--what-if",
            extra.to_str().expect("what-if path"),
        ],
        0,
    );
    assert!(result["rejected"].as_array().expect("rejected").is_empty());
    assert_eq!(result["changes"].as_array().expect("changes").len(), 1);
    assert_eq!(result["changes"][0]["before"]["tier"], "C");
    assert_eq!(result["changes"][0]["after"]["tier"], "B");
    assert_eq!(result["changes"][0]["before"]["outcome"], "review");
    assert_eq!(result["changes"][0]["after"]["outcome"], "accepted");
    assert_eq!(
        tree(&session),
        before,
        "what-if must not write the source session"
    );
}

#[test]
fn explain_refuses_unknown_target_and_marks_stale_solve() {
    let temp = TempDir::new().expect("tempdir");
    let (session, _registry, rules) = init(&temp);
    let observations = write_jsonl(
        &temp,
        "observations.jsonl",
        &[observation("r8", "fund-a", "Alpha Borrower")],
    );
    ingest(&session, &observations);
    solve(&session, &rules);
    let refusal = run_json(
        &[
            "entity",
            "session",
            "explain",
            session.to_str().expect("session path"),
            "missing-obs",
        ],
        2,
    );
    assert_eq!(refusal["refusal"]["code"], "E_ENTITY_ARTIFACT_CONTRACT");
    assert!(
        refusal["refusal"]["next_command"]
            .as_str()
            .unwrap()
            .contains("status")
    );

    let extra = write_jsonl(
        &temp,
        "new-observation.jsonl",
        &[observation("r9", "fund-b", "New Surface")],
    );
    ingest(&session, &extra);
    let stale = run_json(
        &[
            "entity",
            "session",
            "explain",
            session.to_str().expect("session path"),
            "r8",
        ],
        0,
    );
    assert_eq!(stale["stale"], true);
    assert!(
        stale["stale_reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "observations_generation")
    );
    assert!(stale["cluster"].is_null());
}
