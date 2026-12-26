//! Public-command acceptance for `canon entity session frontier` and
//! `canon entity session next` (bd-vdcw.23), plus the shard and claim workflows
//! (bd-umbh). Every flow runs the real binary on temp sessions.

use assert_cmd::Command;
use canon::entity::{
    publication::open_current_stream_generation,
    session_frontier::SESSION_FRONTIER_CLAIMS_STREAM_ID,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};
use tempfile::TempDir;

const RULES: &str = r#"version: canon.entity.session.rules.v1
keys:
  cik: {authoritative: true, single_valued: true}
  lei: {authoritative: true, single_valued: true}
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

fn run_json(args: &[&str], expected_exit: i32) -> Value {
    serde_json::from_slice(&run(args, expected_exit).stdout).expect("JSON stdout")
}

fn path_str(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

fn init(temp: &TempDir, label: &str) -> (PathBuf, PathBuf) {
    let session = temp.path().join(format!("{label}-session"));
    let rules = temp.path().join(format!("{label}-rules.yaml"));
    fs::write(&rules, RULES).unwrap();
    run_json(
        &[
            "entity",
            "session",
            "init",
            "--goal",
            "frontier acceptance",
            "--registry",
            path_str(&temp.path().join(format!("{label}-registry"))),
            "--work-dir",
            path_str(&session),
            "--registry-id",
            "organisations",
            "--prefix",
            "ORG",
            "--zero-pad",
            "4",
        ],
        0,
    );
    (session, rules)
}

fn write_jsonl(temp: &TempDir, name: &str, rows: &[Value]) -> PathBuf {
    let path = temp.path().join(name);
    let text = rows
        .iter()
        .map(|row| serde_json::to_string(row).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{text}\n")).unwrap();
    path
}

fn observation(obs_id: &str, lineage: &str, surface: &str, keys: Value) -> Value {
    json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": keys,
        "source": {"channel": "fixture", "id": "frontier", "lineage": lineage}
    })
}

fn evidence(kind: &str, left: &str, right: &str, lineage: &str) -> Value {
    json!({
        "type": kind,
        "left": left,
        "right": right,
        "basis": {
            "rule": "fixture",
            "left_value": left,
            "right_value": right,
            "steps": ["fixture"]
        },
        "source": {"channel": "agent", "id": format!("{kind}-{lineage}"), "lineage": lineage},
        "asserted_by": "agent:fixture"
    })
}

fn ingest(session: &Path, file: &Path) {
    run_json(
        &[
            "entity",
            "session",
            "ingest",
            path_str(session),
            path_str(file),
        ],
        0,
    );
}

fn assert_evidence(session: &Path, file: &Path) {
    run_json(
        &[
            "entity",
            "session",
            "assert",
            path_str(session),
            path_str(file),
        ],
        0,
    );
}

fn solve(session: &Path, rules: &Path) -> Value {
    run_json(
        &[
            "entity",
            "session",
            "solve",
            path_str(session),
            "--rules",
            path_str(rules),
        ],
        0,
    )
}

#[test]
fn attempt_history_survives_retry_and_lease_release() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "attempt");
    let path = path_str(&session);
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "rows.jsonl",
            &[
                observation("a", "A", "First", json!({})),
                observation("b", "B", "Second", json!({})),
            ],
        ),
    );
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "proof.jsonl",
            &[evidence("name_equivalent", "a", "b", "A")],
        ),
    );
    solve(&session, &rules);
    let claim = run_json(
        &[
            "session",
            "frontier",
            "claim",
            path,
            "--worker",
            "agent",
            "--limit",
            "1",
            "--ttl-secs",
            "60",
        ],
        0,
    );
    let mut input = json!({"version":"canon.session.guidance.v1","budget":{"total":5,"unit":"credits","reviews":1,"work":1},
        "attempts":[{"id":"try-one","request_id":claim["work_items"][0]["requests"][0]["request_id"],
            "claim_id":claim["claim_id"],"worker":"agent","capability_id":"archive","status":"failed","spent":2,"unit":"credits"}]});
    let file = temp.path().join("guide.json");
    let record = |data: &Value, status| {
        fs::write(&file, data.to_string()).unwrap();
        run_json(
            &[
                "session",
                "frontier",
                "record",
                path,
                "--guidance",
                path_str(&file),
            ],
            status,
        )
    };
    assert_eq!(record(&input, 0)["recorded"], 1);
    run_json(
        &[
            "session",
            "frontier",
            "release",
            path,
            "--claim-id",
            claim["claim_id"].as_str().unwrap(),
        ],
        0,
    );
    assert_eq!(record(&input, 0)["recorded"], 0);
    input["attempts"][0]["spent"] = json!(1);
    record(&input, 2);
    input["attempts"][0]["id"] = json!("late");
    record(&input, 2);
    input["attempts"] = json!([]);
    fs::write(&file, input.to_string()).unwrap();
    let plan = run_json(
        &["session", "frontier", path, "--guidance", path_str(&file)],
        0,
    );
    assert_eq!(plan["guidance"]["remaining"], 3);
    assert_eq!(plan["guidance"]["attempts"].as_array().unwrap().len(), 1);
}

#[test]
fn guidance_previews_the_solver_and_charges_failed_attempts_once() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "guidance");
    let path = path_str(&session);
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "observations.jsonl",
            &[
                observation("a", "A", "First", json!({})),
                observation("b", "B", "Second", json!({})),
            ],
        ),
    );
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "first.jsonl",
            &[evidence("name_equivalent", "a", "b", "A")],
        ),
    );
    solve(&session, &rules);
    let original = frontier(&session, &[]);
    let requests = original["work_items"][0]["requests"].as_array().unwrap();
    let slot = requests.iter().find(|r| r["kind"] == "same_slot").unwrap();
    let answer = evidence("same_slot", "a", "b", "C");
    let attempt = json!({"id":"one","request_id":"prior","capability_id":"old","unit":"credits","spent":2,"status":"failed"});
    let input = json!({
        "version":"canon.session.guidance.v1",
        "budget":{"unit":"credits","total":5,"reviews":1,"work":2},
        "capabilities":[
            {"id":"ineligible","authority":"unknown","kind":"same_slot","grain":"organisation","unit":"credits","cost":0},
            {"id":"eligible","authority":"sourced","kind":"same_slot","grain":"organisation","unit":"credits","cost":3}
        ],
        "attempts":[attempt,attempt],
        "scenarios":[{"request_id":slot["request_id"],"outcome":"agreement","authority":"sourced","as_of":"2025-01-01","independent":true,"facts":[answer]}]
    });
    let file = temp.path().join("guide.json");
    fs::write(&file, input.to_string()).unwrap();
    let guided = run_json(
        &[
            "session",
            "frontier",
            path,
            "--guidance",
            path_str(&file),
            "--limit",
            "1",
        ],
        0,
    );
    let g = &guided["guidance"];
    assert_eq!(g["ranked"][0]["request"], *slot, "{g}");
    assert_eq!(
        g["ranked"][0]["effects"][0]["changes"][0]["after"]["tier"],
        "B"
    );
    assert_eq!(g["plan"][0]["capability_id"], "eligible");
    assert_eq!(g["remaining"], 0);
    assert_eq!(g["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(frontier(&session, &[]), original);
    assert_evidence(&session, &write_jsonl(&temp, "second.jsonl", &[answer]));
    assert_eq!(solve(&session, &rules)["summary"]["accepted_tier_b"], 1);
}

#[test]
fn policy_alternatives_are_pinned_across_review_surfaces() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "policy");
    let path = path_str(&session);
    let restrictive = RULES.replace(
        "same_slot, attribute_agreement, name_equivalent",
        "same_slot, name_equivalent",
    );
    fs::write(&rules, &restrictive).unwrap();
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "pair.jsonl",
            &[
                observation("left", "A", "First", json!({})),
                observation("right", "B", "Second", json!({})),
            ],
        ),
    );
    let add = |kind: &str, source: &str| {
        assert_evidence(
            &session,
            &write_jsonl(
                &temp,
                &format!("{kind}.jsonl"),
                &[evidence(kind, "left", "right", source)],
            ),
        );
    };
    add("name_equivalent", "A");
    let initial = solve(&session, &rules);
    fs::write(&rules, RULES).unwrap();
    let view = frontier(&session, &[]);
    let item = &view["work_items"][0];
    assert_eq!(
        item["needed_evidence_kinds"],
        json!(["same_slot"]),
        "{item}"
    );
    assert_eq!(item["requirements"], initial["review"][0]["requirements"]);
    assert_eq!(
        item["requirements"]["alternatives"][0]["additional_types"],
        1
    );
    let explain = run_json(&["session", "explain", path, "left"], 0);
    assert_eq!(
        explain["to_move_up"][0]["requirements"],
        item["requirements"]
    );
    assert_eq!(explain["to_move_up"][0]["requests"], item["requests"]);
    let claim = run_json(
        &[
            "session",
            "frontier",
            "claim",
            path,
            "--worker",
            "w",
            "--limit",
            "1",
            "--ttl-secs",
            "60",
        ],
        0,
    );
    assert_eq!(claim["work_items"][0], *item);
    let next = run(&["session", "next", path], 0);
    assert!(
        String::from_utf8(next.stdout)
            .unwrap()
            .contains("settles_with=same_slot")
    );
    add("attribute_agreement", "C");
    run_json(&["session", "frontier", path], 2);
    fs::write(&rules, &restrictive).unwrap();
    let unchanged = solve(&session, &rules);
    assert_eq!(unchanged["summary"]["review"], 1, "{unchanged}");
    assert_eq!(unchanged["review"][0]["lineage_count"], 2);
    assert_eq!(
        unchanged["review"][0]["requirements"]["credited_types"],
        json!(["name_equivalent"])
    );
    let mixed = RULES.replace("  min_distinct_evidence_types: 2", "  any_of:\n    - {min_evidence_types: 3, min_independent_origins: 2}\n    - {min_evidence_types: 2, min_independent_origins: 4}");
    fs::write(&rules, &mixed).unwrap();
    let other = solve(&session, &rules);
    assert_ne!(
        other["inputs"]["rules_hash"],
        initial["inputs"]["rules_hash"]
    );
    assert_eq!(other["summary"]["review"], 1);
    let alternatives = &other["review"][0]["requirements"]["alternatives"];
    assert_eq!(alternatives[0]["additional_types"], 1);
    assert_eq!(alternatives[0]["additional_origins"], 0);
    assert_eq!(alternatives[1]["additional_types"], 0);
    assert_eq!(alternatives[1]["additional_origins"], 1);
    add("same_slot", "C");
    assert_eq!(solve(&session, &rules)["summary"]["accepted_tier_b"], 1);
}

#[test]
fn discovery_candidates_are_claimable_without_granting_identity() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "discovery");
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "observations.jsonl",
            &[
                observation("one", "a", "J S Cedar LLC", json!({})),
                observation("two", "b", "JS Cedarr, LLC", json!({})),
            ],
        ),
    );
    run_json(
        &[
            "session",
            "derive",
            path_str(&session),
            "--builtin-profile",
            "organization-name-review",
        ],
        0,
    );
    let initial = solve(&session, &rules);
    assert_eq!(initial["summary"]["accepted_tier_b"], 0, "{initial}");
    let untouched = run_json(
        &["session", "commit", path_str(&session), "--bump", "patch"],
        1,
    );
    assert_eq!(untouched["outcome"], "nothing_to_commit");
    assert!(frontier(&session, &[])["discovery"].is_null());
    let candidates = || frontier(&session, &["--include-candidates"]);
    let view = candidates();
    let pair = &view["discovery"]["candidates"][0];
    let id = pair["frontier_id"].as_str().unwrap();
    assert_eq!(pair["endpoints"], json!(["one", "two"]));
    assert!((8_000..10_000).contains(&pair["score_units"].as_u64().unwrap()));
    assert!(
        pair["basis"]["rule"]
            .as_str()
            .unwrap()
            .contains("string_similarity")
    );
    assert!(view["work_items"].as_array().unwrap().is_empty());
    let bounded = frontier(&session, &["--include-candidates", "--limit", "0"]);
    assert_eq!(bounded["discovery"]["eligible_pairs"], 1);
    assert_eq!(bounded["discovery"]["omitted_pairs"], 1);
    assert_eq!(bounded["discovery"]["candidates"], json!([]));
    let claim = |worker: &str| {
        run_json(
            &[
                "session",
                "frontier",
                "claim",
                path_str(&session),
                "--include-candidates",
                "--worker",
                worker,
                "--limit",
                "1",
                "--ttl-secs",
                "120",
            ],
            0,
        )
    };
    let first = claim("one");
    assert_eq!(first["frontier_ids"], json!([id]));
    assert!(claim("two")["claim_id"].is_null());
    let mut alternative = evidence("name_similar", "two", "one", "ranking");
    alternative["basis"]["score_units"] = json!(10_000);
    assert_evidence(&session, &write_jsonl(&temp, "rank.jsonl", &[alternative]));
    let stale = run_json(
        &[
            "session",
            "frontier",
            path_str(&session),
            "--include-candidates",
        ],
        2,
    );
    assert_eq!(stale["refusal"]["detail"]["reason"], "stale_solve");
    solve(&session, &rules);
    assert_eq!(
        candidates()["discovery"]["candidates"][0]["frontier_id"],
        id
    );
    assert_eq!(
        candidates()["discovery"]["candidates"][0]["score_units"],
        10_000
    );
    assert!(claim("three")["claim_id"].is_null());
    run_json(
        &[
            "session",
            "frontier",
            "release",
            path_str(&session),
            "--claim-id",
            first["claim_id"].as_str().unwrap(),
        ],
        0,
    );
    assert_eq!(claim("four")["frontier_ids"], json!([id]));
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "proof.jsonl",
            &[
                evidence("attribute_agreement", "one", "two", "a"),
                evidence("same_slot", "one", "two", "b"),
            ],
        ),
    );
    assert_eq!(solve(&session, &rules)["summary"]["accepted_tier_b"], 1);
    assert_eq!(candidates()["discovery"]["candidates"], json!([]));
}

#[test]
fn discovery_respects_a_cannot_link_across_an_accepted_alias() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "discovery-veto");
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "observations.jsonl",
            &[
                observation("a", "a", "Cedar LLC", json!({})),
                observation("b", "b", "Cedar Company", json!({})),
                observation("c", "c", "Cedar Holdings LLC", json!({})),
            ],
        ),
    );
    let similar = evidence("name_similar", "a", "c", "comparison");
    assert_evidence(&session, &write_jsonl(&temp, "similar.jsonl", &[similar]));
    solve(&session, &rules);
    assert_eq!(
        frontier(&session, &["--include-candidates"])["discovery"]["eligible_pairs"],
        1
    );
    let mut veto = evidence("distinct", "b", "c", "review");
    veto["basis"]["authority"] = json!("reviewed");
    let mut alias = evidence("asserted_alias", "a", "b", "review");
    alias["asserted_by"] = json!("human:test-reviewer");
    assert_evidence(&session, &write_jsonl(&temp, "veto.jsonl", &[alias, veto]));
    assert_eq!(solve(&session, &rules)["summary"]["accepted_tier_a"], 1);
    let view = frontier(&session, &["--include-candidates"]);
    assert_eq!(view["discovery"]["eligible_pairs"], 0, "{view}");
}

#[test]
fn discovery_budget_preserves_room_for_another_name_family() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "discovery-budget");
    let rows = (0..104)
        .map(|index| {
            observation(
                &format!("row-{index}"),
                "a",
                &format!("Company {index}"),
                json!({}),
            )
        })
        .collect::<Vec<_>>();
    ingest(&session, &write_jsonl(&temp, "rows.jsonl", &rows));
    let mut comparisons = (1..102)
        .map(|index| {
            let mut record = evidence("name_similar", "row-0", &format!("row-{index}"), "a");
            record["basis"]["score_units"] = json!(10_000 - index);
            record
        })
        .collect::<Vec<_>>();
    comparisons.push(evidence("name_similar", "row-102", "row-103", "a"));
    assert_evidence(
        &session,
        &write_jsonl(&temp, "comparisons.jsonl", &comparisons),
    );
    solve(&session, &rules);
    let view = frontier(&session, &["--include-candidates", "--limit", "2"]);
    let discovery = &view["discovery"];
    assert_eq!(discovery["eligible_pairs"], 102, "{discovery}");
    assert_eq!(discovery["omitted_pairs"], 100, "{discovery}");
    assert_eq!(
        discovery["candidates"][0]["endpoints"],
        json!(["row-0", "row-1"])
    );
    assert_eq!(
        discovery["candidates"][1]["endpoints"],
        json!(["row-102", "row-103"])
    );
    let default_limit = frontier(&session, &["--include-candidates"]);
    assert_eq!(
        default_limit["discovery"]["candidates"]
            .as_array()
            .unwrap()
            .len(),
        100
    );
    assert_eq!(default_limit["discovery"]["omitted_pairs"], 2);
}

fn frontier(session: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["entity", "session", "frontier", path_str(session)];
    args.extend_from_slice(extra);
    run_json(&args, 0)
}

fn group<'a>(frontier: &'a Value, id: &str) -> Option<&'a Value> {
    frontier["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["group_id"] == id)
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_string())
        .collect()
}

fn frontier_ids(frontier: &Value) -> BTreeSet<String> {
    frontier["work_items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["frontier_id"].as_str().unwrap().to_string())
        .chain(
            frontier["unresolved_keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key["frontier_id"].as_str().unwrap().to_string()),
        )
        .collect()
}

/// 20 pairs missing an independent origin, 7 missing a second evidence type,
/// 3 contradictions (key conflicts), plus one lone keyed surface.
fn thirty_item_fixture(temp: &TempDir) -> (PathBuf, PathBuf, Vec<Value>, Vec<Value>) {
    let (session, rules) = init(temp, "thirty");
    let mut observations = Vec::new();
    let mut proof = Vec::new();
    for index in 0..20 {
        let (left, right) = (format!("P{index:02}a"), format!("P{index:02}b"));
        observations.push(observation(
            &left,
            "fundA",
            &format!("Origin Left {index}"),
            json!({}),
        ));
        observations.push(observation(
            &right,
            "fundA",
            &format!("Origin Right {index}"),
            json!({}),
        ));
        proof.push(evidence("same_slot", &left, &right, "fundA"));
        proof.push(evidence("name_equivalent", &left, &right, "fundA"));
    }
    for index in 0..7 {
        let (left, right) = (format!("Q{index:02}a"), format!("Q{index:02}b"));
        observations.push(observation(
            &left,
            "fundA",
            &format!("Kind Left {index}"),
            json!({}),
        ));
        observations.push(observation(
            &right,
            "fundB",
            &format!("Kind Right {index}"),
            json!({}),
        ));
        proof.push(evidence("same_slot", &left, &right, "fundA"));
    }
    for index in 0..3 {
        let (left, right) = (format!("C{index:02}a"), format!("C{index:02}b"));
        observations.push(observation(
            &left,
            "fundA",
            &format!("Clash Left {index}"),
            json!({"cik": format!("{}1", index + 1)}),
        ));
        observations.push(observation(
            &right,
            "fundB",
            &format!("Clash Right {index}"),
            json!({"cik": format!("{}2", index + 1)}),
        ));
        proof.push(evidence("same_slot", &left, &right, "fundA"));
        proof.push(evidence("name_equivalent", &left, &right, "fundB"));
    }
    observations.push(observation(
        "S1",
        "fundA",
        "Lone Keyed",
        json!({"cik": "999"}),
    ));
    ingest(
        &session,
        &write_jsonl(temp, "thirty-obs.jsonl", &observations),
    );
    assert_evidence(&session, &write_jsonl(temp, "thirty-ev.jsonl", &proof));
    solve(&session, &rules);
    (session, rules, observations, proof)
}

#[test]
fn groups_counts_coverage_and_the_supply_and_resolve_loop() {
    let temp = TempDir::new().unwrap();
    let (session, rules, observations, proof) = thirty_item_fixture(&temp);

    let before = frontier(&session, &[]);
    eprintln!("frontier before: {before}");
    assert_eq!(before["version"], "canon.entity.session.frontier.v1");
    let mut partition_union = BTreeSet::new();
    for index in 0..4 {
        let shard_spec = format!("{index}/4");
        let sharded = frontier(&session, &["--shard", &shard_spec, "--emit", "json"]);
        assert_eq!(sharded["partition"]["index"], index);
        assert_eq!(sharded["partition"]["total"], 4);
        assert!(
            frontier_ids(&sharded)
                .into_iter()
                .all(|id| partition_union.insert(id)),
            "shard {index} overlaps"
        );
    }
    assert_eq!(partition_union, frontier_ids(&before));
    let limited = frontier(&session, &["--limit", "7"]);
    assert_eq!(frontier_ids(&limited).len(), 7);
    let shard_limited = frontier(
        &session,
        &["--shard", "0/4", "--limit", "7", "--emit", "json"],
    );
    assert_eq!(shard_limited["partition"]["limit"], 7);
    assert_eq!(frontier_ids(&shard_limited).len(), 7);
    let invalid_shard = canon()
        .args([
            "entity",
            "session",
            "frontier",
            path_str(&session),
            "--shard",
            "4/4",
        ])
        .output()
        .expect("canon runs");
    assert_eq!(invalid_shard.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&invalid_shard.stderr).contains("index must be smaller"),
        "invalid shard syntax is rejected before reading session data"
    );
    assert_eq!(before["components"].as_array().unwrap().len(), 3);
    let origin = group(&before, "needs_independent_origin").expect("origin group");
    let kind = group(&before, "needs_second_evidence_type").expect("kind group");
    let human = group(&before, "needs_human").expect("human group");
    assert_eq!(origin["items"], 20);
    assert_eq!(kind["items"], 7);
    assert_eq!(human["items"], 3);
    assert_eq!(origin["missing"], "needs_independent_origin");
    assert_eq!(
        strings(&origin["settles_with"]),
        ["attribute_agreement", "name_equivalent", "same_slot"]
    );
    assert_eq!(
        strings(&kind["settles_with"]),
        ["attribute_agreement", "name_equivalent"]
    );
    assert!(human["settles_with"].as_array().unwrap().is_empty());
    assert_eq!(origin["surfaces"].as_array().unwrap().len(), 40);
    assert_eq!(origin["observation_count"], 40);

    // Coverage for key family cik equals counts made independently here from
    // the rows: attempted = distinct surfaces carrying a cik, per source; the
    // six clashing surfaces are conflicted, the lone keyed one is unresolved.
    let mut independent = BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for row in &observations {
        if row["keys"].get("cik").is_some() {
            independent
                .entry(row["source"]["lineage"].as_str().unwrap().to_string())
                .or_default()
                .insert(row["surface"].as_str().unwrap().to_string());
        }
    }
    let cik_rows = before["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["key_family"] == "cik")
        .collect::<Vec<_>>();
    assert_eq!(cik_rows.len(), independent.len());
    for row in cik_rows {
        let expected = independent[row["source"].as_str().unwrap()].len() as u64;
        assert_eq!(row["attempted"], expected, "{row}");
        assert_eq!(
            row["supported"].as_u64().unwrap()
                + row["conflicted"].as_u64().unwrap()
                + row["unresolved"].as_u64().unwrap(),
            expected
        );
    }
    let fund_a = before["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key_family"] == "cik" && row["source"] == "fundA")
        .unwrap();
    assert_eq!(fund_a["attempted"], 4);
    assert_eq!(fund_a["conflicted"], 3);
    // The lone keyed surface mints on its authoritative key: supported.
    assert_eq!(fund_a["supported"], 1);
    assert_eq!(fund_a["unresolved"], 0);
    let listed = before["unresolved_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["value"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(listed.contains(&"999".to_string()), "{listed:?}");
    assert!(
        listed.contains(&"11".to_string()) && listed.contains(&"12".to_string()),
        "key values in a contradiction are listed: {listed:?}"
    );

    // No action language anywhere in the JSON.
    let text = before.to_string();
    for forbidden in ["\"how\"", "\"command\"", "\"recipe\"", "next_command"] {
        assert!(!text.contains(forbidden), "{forbidden}");
    }

    // `next` prints the same groups and counts and nothing that is not in the
    // JSON: parse the summary back against the JSON.
    let next = String::from_utf8(run(&["entity", "session", "next", path_str(&session)], 0).stdout)
        .unwrap();
    let alias = String::from_utf8(
        run(
            &[
                "entity",
                "session",
                "frontier",
                path_str(&session),
                "--emit",
                "summary",
            ],
            0,
        )
        .stdout,
    )
    .unwrap();
    assert_eq!(next, alias, "next is frontier --emit summary");
    let mut group_lines = BTreeMap::new();
    for line in next.lines() {
        if let Some(rest) = line.strip_prefix("group ") {
            let fields = rest
                .split_whitespace()
                .filter_map(|field| field.split_once('='))
                .collect::<BTreeMap<_, _>>();
            group_lines.insert(fields["id"].to_string(), fields.clone());
            let json_group = group(&before, fields["id"]).expect("summary group is in the JSON");
            assert_eq!(fields["items"], json_group["items"].to_string());
            assert_eq!(
                fields["surfaces"],
                json_group["surfaces"].as_array().unwrap().len().to_string()
            );
            assert_eq!(
                fields["observations"],
                json_group["observation_count"].to_string()
            );
            assert_eq!(
                fields["settles_with"],
                strings(&json_group["settles_with"]).join(",")
            );
        }
    }
    assert_eq!(group_lines.len(), 3, "{next}");
    assert!(next.contains(&format!(
        "solve_hash={}",
        before["solve_hash"].as_str().unwrap()
    )));

    // Shuffled input order: byte-identical JSON.
    let shuffled = TempDir::new().unwrap();
    let (shuffled_session, shuffled_rules) = init(&shuffled, "thirty");
    let mut reversed = observations.clone();
    reversed.reverse();
    ingest(
        &shuffled_session,
        &write_jsonl(&shuffled, "obs.jsonl", &reversed),
    );
    let mut reversed_proof = proof.clone();
    reversed_proof.reverse();
    assert_evidence(
        &shuffled_session,
        &write_jsonl(&shuffled, "ev.jsonl", &reversed_proof),
    );
    solve(&shuffled_session, &shuffled_rules);
    let mut lhs = before.clone();
    let mut rhs = frontier(&shuffled_session, &[]);
    // solve_hash covers the recorded generation ids, which differ per directory;
    // everything the frontier says about the session must be identical.
    lhs["solve_hash"] = Value::Null;
    rhs["solve_hash"] = Value::Null;
    assert_eq!(
        serde_json::to_string(&lhs).unwrap(),
        serde_json::to_string(&rhs).unwrap()
    );

    // Supply evidence for the 20 from a new origin and re-solve: the group goes.
    let supplied = (0..20)
        .map(|index| {
            evidence(
                "name_equivalent",
                &format!("P{index:02}a"),
                &format!("P{index:02}b"),
                "fundC",
            )
        })
        .collect::<Vec<_>>();
    assert_evidence(&session, &write_jsonl(&temp, "supply.jsonl", &supplied));
    // Before the re-solve the old solve is stale: a stale solve refuses.
    let stale = run_json(&["entity", "session", "frontier", path_str(&session)], 2);
    assert_eq!(stale["refusal"]["detail"]["reason"], "stale_solve");
    solve(&session, &rules);
    let after = frontier(&session, &[]);
    eprintln!("frontier after: {after}");
    assert!(
        group(&after, "needs_independent_origin").is_none(),
        "the supplied origin settled the group"
    );
    assert_eq!(
        group(&after, "needs_second_evidence_type").unwrap()["items"],
        7
    );
    assert_eq!(group(&after, "needs_human").unwrap()["items"], 3);
}

#[test]
fn a_vetoed_pair_is_listed_once_and_not_offered_for_corroboration() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "vetoed");
    let observations = write_jsonl(
        &temp,
        "vetoed-observations.jsonl",
        &[
            observation("a", "fundA", "Harbor Point Capital", json!({})),
            observation("b", "fundB", "Harbor Point Capital Partners", json!({})),
            observation("c", "fundA", "Lakeside Holdings", json!({})),
            observation("d", "fundB", "Lakeside Holdings Group", json!({})),
        ],
    );
    ingest(&session, &observations);
    let support = write_jsonl(
        &temp,
        "vetoed-support.jsonl",
        &[
            evidence("name_equivalent", "a", "b", "fundA"),
            evidence("name_equivalent", "c", "d", "fundA"),
        ],
    );
    assert_evidence(&session, &support);

    let before_solve = solve(&session, &rules);
    assert_eq!(before_solve["summary"]["review"], 2);
    let before = frontier(&session, &[]);
    let before_items = before["work_items"].as_array().unwrap();
    assert_eq!(before_items.len(), 2);
    assert!(
        before_items
            .iter()
            .all(|item| item["missing"] == "needs_second_evidence_type")
    );

    let veto = write_jsonl(
        &temp,
        "vetoed-distinct.jsonl",
        &[json!({
            "type": "distinct",
            "left": "a",
            "right": "b",
            "basis": {"authority": "authoritative_incompatibility"},
            "source": {"channel": "human", "id": "review:fixture"},
            "asserted_by": "human:fixture"
        })],
    );
    assert_evidence(&session, &veto);

    let after_solve = solve(&session, &rules);
    assert_eq!(
        after_solve["summary"]["review"], 1,
        "the vetoed pair is no longer a review pair"
    );
    assert_eq!(after_solve["summary"]["contradiction"], 1);
    assert_eq!(after_solve["summary"]["suppressed_by_cannot_link"], 1);

    let after = frontier(&session, &[]);
    let after_items = after["work_items"].as_array().unwrap();
    let on_vetoed_pair = after_items
        .iter()
        .filter(|item| strings(&item["surfaces"]).contains(&"Harbor Point Capital".to_string()))
        .collect::<Vec<_>>();
    assert_eq!(on_vetoed_pair.len(), 1, "the vetoed pair appears once");
    assert_eq!(on_vetoed_pair[0]["missing"], "needs_human");
    assert_eq!(
        on_vetoed_pair[0]["cannot_link_vetoes"][0]["reason"],
        "distinct"
    );
    assert!(
        on_vetoed_pair[0]["needed_evidence_kinds"]
            .as_array()
            .is_none_or(|kinds| kinds.is_empty()),
        "no further evidence is requested for a vetoed pair"
    );
    // The pair without a veto is still offered for corroboration.
    let untouched = after_items
        .iter()
        .filter(|item| strings(&item["surfaces"]).contains(&"Lakeside Holdings".to_string()))
        .collect::<Vec<_>>();
    assert_eq!(untouched.len(), 1);
    assert_eq!(untouched[0]["missing"], "needs_second_evidence_type");
    assert_eq!(after_items.len(), 2);

    // A person answering settles it: nothing about the pair is left to ask.
    let review = write_jsonl(
        &temp,
        "vetoed-review.jsonl",
        &[json!({
            "type": "distinct",
            "left": "a",
            "right": "b",
            "basis": {"authority": "reviewed"},
            "source": {"channel": "human", "id": "review:answer"},
            "asserted_by": "human:fixture"
        })],
    );
    assert_evidence(&session, &review);
    let settled = solve(&session, &rules);
    assert_eq!(settled["summary"]["contradiction"], 0);
    assert_eq!(settled["summary"]["review"], 1);
    let items = frontier(&session, &[]);
    let items = items["work_items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["missing"], "needs_second_evidence_type");
    assert!(strings(&items[0]["surfaces"]).contains(&"Lakeside Holdings".to_string()));
}

#[test]
fn overlapping_origins_count_as_one_and_independent_ones_do_not() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "origins");
    let with_ancestry = |obs_id: &str, surface: &str, origins: &[&str]| {
        json!({
            "obs_id": obs_id,
            "entity_type": "organisation",
            "surface": surface,
            "keys": {},
            "source": {
                "channel": "fixture",
                "id": "frontier",
                "ancestry": {"status": "known", "origin_source_ids": origins}
            }
        })
    };
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "origins-obs.jsonl",
            &[
                // Share origin "y": one origin component.
                with_ancestry("o1", "Overlap Left", &["x", "y"]),
                with_ancestry("o2", "Overlap Right", &["y", "z"]),
                // Disjoint origins: two independent components.
                with_ancestry("d1", "Disjoint Left", &["p"]),
                with_ancestry("d2", "Disjoint Right", &["q"]),
            ],
        ),
    );
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "origins-ev.jsonl",
            &[
                evidence("same_slot", "o1", "o2", "x"),
                evidence("name_equivalent", "o1", "o2", "z"),
                evidence("same_slot", "d1", "d2", "p"),
                evidence("name_equivalent", "d1", "d2", "q"),
            ],
        ),
    );
    solve(&session, &rules);
    let result = frontier(&session, &[]);
    eprintln!("origins frontier: {result}");
    let origin = group(&result, "needs_independent_origin").expect("overlap is listed");
    assert_eq!(origin["items"], 1);
    let surfaces = strings(&origin["surfaces"]);
    assert_eq!(surfaces, ["Overlap Left", "Overlap Right"]);
    assert!(
        !surfaces
            .iter()
            .any(|surface| surface.starts_with("Disjoint")),
        "an item already at two independent origins is not listed"
    );
}

#[test]
fn history_requests_and_the_seed_neighbourhood() {
    let temp = TempDir::new().unwrap();
    let (session, rules) = init(&temp, "history");
    let row = |obs_id: &str, lineage: &str, surface: &str, context: Value, keys: Value| {
        json!({
            "obs_id": obs_id,
            "entity_type": "organisation",
            "surface": surface,
            "keys": keys,
            "context": context,
            "source": {"channel": "fixture", "id": "frontier", "lineage": lineage}
        })
    };
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "history-obs.jsonl",
            &[
                row(
                    "h1",
                    "fundA",
                    "Beacon Sponsor LLC",
                    json!({"deal": "D1", "loan": "L7", "role": "sponsor", "as_of_date": "2025-06-30"}),
                    json!({"cik": "500"}),
                ),
                row(
                    "h2",
                    "fundB",
                    "Beacon Sponsor",
                    json!({"deal": "D1", "loan": "L7", "role": "sponsor", "as_of_date": "2025-03-31"}),
                    json!({}),
                ),
                // A unit of the firm "Beacon Sponsor LLC": role-marked, no part_of record.
                row(
                    "u1",
                    "fundA",
                    "Beacon Sponsor LLC Fund II",
                    json!({"role": "fund", "parent": "Beacon Sponsor LLC"}),
                    json!({"cik": "501"}),
                ),
                // An unrelated look-alike sharing a token, with its own review item.
                row("l1", "fundA", "Beacon Hill Partners", json!({}), json!({})),
                row(
                    "l2",
                    "fundB",
                    "Beacon Hill Partners LP",
                    json!({}),
                    json!({}),
                ),
            ],
        ),
    );
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "history-ev.jsonl",
            &[
                evidence("name_equivalent", "h1", "h2", "fundA"),
                evidence("name_equivalent", "l1", "l2", "fundA"),
            ],
        ),
    );
    solve(&session, &rules);
    let before = frontier(&session, &[]);
    eprintln!("history frontier before: {before}");
    let requests = before["history_requests"].as_array().unwrap();
    let sponsor = requests
        .iter()
        .find(|request| request["scope"]["role"] == "sponsor")
        .expect("history request for the sponsor pair");
    assert_eq!(sponsor["need"], "prior_observations");
    assert_eq!(sponsor["scope"]["deal"], "D1");
    assert_eq!(sponsor["scope"]["loan"], "L7");
    assert_eq!(sponsor["before"], "2025-03-31");
    assert_eq!(strings(&sponsor["settles_with"]), ["same_slot"]);

    // Seeded by the firm: its missing LEI, the unit's missing part_of
    // evidence, and the sponsor pair, but not the look-alike's own review item.
    let seeded = frontier(&session, &["--seed-entity", "Beacon Sponsor LLC"]);
    eprintln!("history frontier seeded: {seeded}");
    let seed = &seeded["seed"];
    let missing_keys = seed["unresolved_keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| {
            (
                key["entity"].as_str().unwrap().to_string(),
                key["namespace"].as_str().unwrap().to_string(),
            )
        })
        .collect::<Vec<_>>();
    assert!(missing_keys.contains(&("Beacon Sponsor LLC".to_string(), "lei".to_string())));
    assert!(missing_keys.contains(&("Beacon Sponsor LLC Fund II".to_string(), "lei".to_string())));
    let units = seed["unresolved_units"].as_array().unwrap();
    assert_eq!(units.len(), 1, "{units:?}");
    assert_eq!(units[0]["surface"], "Beacon Sponsor LLC Fund II");
    assert_eq!(strings(&units[0]["settles_with"]), ["part_of"]);
    let seeded_text = seeded.to_string();
    assert!(
        !seeded_text.contains("Beacon Hill"),
        "the look-alike's own review items stay out of the seed's frontier"
    );
    assert!(
        seeded["history_requests"].as_array().unwrap().len() == 1,
        "only the seed's own history is requested"
    );
    // Without a seed the look-alike review item is in the frontier.
    assert!(before.to_string().contains("Beacon Hill Partners"));

    // An unknown seed refuses.
    let missing = run_json(
        &[
            "entity",
            "session",
            "frontier",
            path_str(&session),
            "--seed-entity",
            "Nobody",
        ],
        2,
    );
    assert!(
        missing["refusal"]["message"]
            .as_str()
            .unwrap()
            .contains("Nobody")
    );

    // Supply the earlier same_slot evidence and re-solve: the request goes.
    assert_evidence(
        &session,
        &write_jsonl(
            &temp,
            "history-more.jsonl",
            &[evidence("same_slot", "h1", "h2", "fundB")],
        ),
    );
    solve(&session, &rules);
    let after = frontier(&session, &[]);
    eprintln!("history frontier after: {after}");
    assert!(
        after["history_requests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|request| request["scope"]["role"] != "sponsor"),
        "same_slot evidence removed the request"
    );
}

#[test]
fn concurrent_frontier_claims_are_disjoint_and_expired_leases_recover() {
    const WORKERS: usize = 8;
    const BARRIER: &str = "CANON_TEST_FAILPOINT_PUBLICATION_BARRIER";
    const PARTICIPANTS: &str = "CANON_TEST_FAILPOINT_PUBLICATION_PARTICIPANTS";
    const MARKER: &str = "CANON_TEST_FAILPOINT_PUBLICATION_MARKER_ID";

    let temp = TempDir::new().unwrap();
    let (session, _, _, _) = thirty_item_fixture(&temp);
    let barrier = temp.path().join("claim-publication-barrier");
    let mut workers = Vec::new();
    for worker_id in 0..WORKERS {
        let session = session.clone();
        let barrier = barrier.clone();
        workers.push(thread::spawn(move || {
            let output = canon()
                .args([
                    "entity",
                    "session",
                    "frontier",
                    "claim",
                    path_str(&session),
                    "--worker",
                    &format!("worker-{worker_id}"),
                    "--limit",
                    "1",
                    "--ttl-secs",
                    "120",
                    "--emit",
                    "json",
                ])
                .env(BARRIER, &barrier)
                .env(PARTICIPANTS, WORKERS.to_string())
                .env(MARKER, worker_id.to_string())
                .output()
                .expect("frontier claim process starts");
            assert_eq!(
                output.status.code(),
                Some(0),
                "claim worker {worker_id} stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice::<Value>(&output.stdout).expect("claim JSON")
        }));
    }
    let claimed = workers
        .into_iter()
        .map(|worker| worker.join().expect("claim worker thread completes"))
        .collect::<Vec<_>>();
    let mut claimed_ids = BTreeSet::new();
    let mut claim_ids = BTreeSet::new();
    for response in &claimed {
        assert_eq!(
            response["frontier_ids"].as_array().unwrap().len(),
            1,
            "{response}"
        );
        let frontier_id = response["frontier_ids"][0].as_str().unwrap().to_string();
        assert!(
            claimed_ids.insert(frontier_id),
            "double-claimed item: {response}"
        );
        claim_ids.insert(response["claim_id"].as_str().unwrap().to_string());
    }
    assert_eq!(claimed_ids.len(), WORKERS);
    assert_eq!(claim_ids.len(), WORKERS);

    let claim = |worker: &str, ttl: &str| {
        run_json(
            &[
                "entity",
                "session",
                "frontier",
                "claim",
                path_str(&session),
                "--worker",
                worker,
                "--limit",
                "1",
                "--ttl-secs",
                ttl,
                "--emit",
                "json",
            ],
            0,
        )
    };
    let expiring = claim("short-lease", "1");
    let expiring_frontier_id = expiring["frontier_ids"][0].as_str().unwrap().to_string();
    thread::sleep(Duration::from_secs(2));
    let recovered = claim("recovery-worker", "120");
    assert_eq!(
        recovered["frontier_ids"][0], expiring_frontier_id,
        "the expired task returns to the frontier"
    );
    let claim_id = recovered["claim_id"].as_str().unwrap();
    let released = run_json(
        &[
            "entity",
            "session",
            "frontier",
            "release",
            path_str(&session),
            "--claim-id",
            claim_id,
        ],
        0,
    );
    assert_eq!(released["released"], true);
    let after_release = claim("after-release", "120");
    assert_eq!(after_release["frontier_ids"][0], expiring_frontier_id);

    let claim_stream = open_current_stream_generation(&session, SESSION_FRONTIER_CLAIMS_STREAM_ID)
        .expect("claim event stream is committed");
    let claim_events = claim_stream
        .logical_paths()
        .filter(|path| path.starts_with("frontier/leases/"))
        .map(|path| {
            serde_json::from_slice::<Value>(
                claim_stream
                    .read_logical_file(path)
                    .expect("claim event is stored"),
            )
            .expect("claim event is JSON")
        })
        .collect::<Vec<_>>();
    assert_eq!(claim_events.len(), WORKERS + 4);
    assert_eq!(
        claim_events
            .iter()
            .filter(|event| event["action"] == "release")
            .count(),
        1,
        "release appends an event without rewriting prior lease records"
    );
}

#[test]
fn a_lease_still_holds_after_another_worker_solves_again() {
    let temp = TempDir::new().unwrap();
    let (session, rules, _, _) = thirty_item_fixture(&temp);
    let claim = |worker: &str, limit: &str| {
        run_json(
            &[
                "entity",
                "session",
                "frontier",
                "claim",
                path_str(&session),
                "--worker",
                worker,
                "--limit",
                limit,
                "--ttl-secs",
                "120",
                "--emit",
                "json",
            ],
            0,
        )
    };
    let first = claim("first", "1");
    let held = first["frontier_ids"][0].clone();

    // an unrelated row changes the solve but not the leased item
    ingest(
        &session,
        &write_jsonl(
            &temp,
            "later-obs.jsonl",
            &[observation(
                "L1",
                "fundA",
                "Later Arrival",
                json!({"cik": "555"}),
            )],
        ),
    );
    solve(&session, &rules);
    assert!(
        frontier_ids(&frontier(&session, &["--emit", "json"])).contains(held.as_str().unwrap()),
        "the leased item is still unresolved"
    );

    let second = claim("second", "1000");
    assert_ne!(second["solve_hash"], first["solve_hash"]);
    let handed_out = second["frontier_ids"].as_array().unwrap();
    assert!(!handed_out.is_empty());
    assert!(!handed_out.contains(&held), "double-claimed {held}");
}
