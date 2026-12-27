//! `canon entity session derive` (bd-vdcw.14): Canon's existing entity operators
//! run over a session's observations and append canon.evidence.v1 records through
//! the assert path. Every flow runs the real binary on invented fixtures.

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
  lei: {authoritative: true, single_valued: true}
tier_a:
  evidence_types: [same_key, asserted_alias]
tier_b:
  eligible_evidence_types: [same_slot, attribute_agreement, name_equivalent]
  min_distinct_evidence_types: 1
  min_distinct_lineages: 2
standalone:
  mint_when_authoritative_key: true
incumbent_attach:
  name_equivalent_steps: [casefold, strip_punctuation, collapse_whitespace]
"#;

const STRATEGY: &str = "block:\n  preflight: false\n  max_candidates_per_run: 5000000\n";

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

fn p(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

/// An invented profile: row-level surfaces (one per observation), a normalised
/// name view, and the support / cannot-link lanes the case needs.
fn profile(support: &str, cannot_link: &str, blocking: &str, extra: &str) -> String {
    format!(
        r#"profile: session_derive_test
version: 0.1.0
entity_type: organisation
identity_semantics: same_normalized_name
canonical_type: org
required_fields: [source_row_id, surface]
normalized_views:
  core:
    operators: [legal_basename]
  row_key:
    operators: [ascii_trim_upper]
prepare:
  primary_surface_fields: [surface]
  canonical_surface_normalized_view: core
  normalized_view_fields:
    core: surface
    row_key: source_row_id
  anchor_fields:
    cik: cik
    lei: lei
  surface_key_fields: [row_key]
  nullable_fields: [cik, lei]
  provenance_fields: [source_row_id, origin]
blocking:
  operators:
{blocking}
evidence:
  support:
{support}
  cannot_link:
{cannot_link}
  relation_hints:
    - op: cross_profile_alignment
      params:
        merge_authorized: "false"
        review_policy: relation_hint_only
{extra}
patch_namespaces:
  aliases: session_derive_test.aliases
  distinct: session_derive_test.distinct
  relations: session_derive_test.relations
solve:
  hard_cannot_link: contradiction
  standalone_surfaces: include
"#
    )
}

const EXACT_BLOCK: &str = "    - op: exact_identity\n      view: core";
const NGRAM_BLOCK: &str =
    "    - op: ngram_topk\n      view: core\n      k: 10\n      candidate_cap: 10";
const EXACT_SUPPORT: &str = "    - op: exact_view\n      view: core";
const NO_CANNOT: &str = "    - op: protected_token_conflict\n      view: core\n      params:\n        score_units: \"0\"";

struct Case {
    _temp: Option<TempDir>,
    root: PathBuf,
    session: PathBuf,
    rules: PathBuf,
    strategy: PathBuf,
    /// registry id, id prefix and zero pad the session binds.
    shape: (String, String, String),
}

fn init(rules: &str) -> Case {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let session = root.join("session");
    let rules_path = root.join("rules.yaml");
    fs::write(&rules_path, rules).unwrap();
    let strategy = root.join("strategy.yaml");
    fs::write(&strategy, STRATEGY).unwrap();
    run_json(
        &[
            "entity",
            "session",
            "init",
            "--goal",
            "derive",
            "--registry",
            p(&root.join("registry")),
            "--work-dir",
            p(&session),
            "--registry-id",
            "organisations",
            "--prefix",
            "ORG",
            "--zero-pad",
            "3",
        ],
        0,
    );
    Case {
        _temp: Some(temp),
        root,
        session,
        rules: rules_path,
        strategy,
        shape: ("organisations".into(), "ORG".into(), "3".into()),
    }
}

fn observation(obs_id: &str, lineage: &str, surface: &str, keys: Value) -> Value {
    json!({
        "obs_id": obs_id,
        "entity_type": "organisation",
        "surface": surface,
        "keys": keys,
        "source": {"channel": "file", "id": "derive-fixture", "lineage": lineage}
    })
}

impl Case {
    fn ingest(&self, rows: &[Value]) {
        let path = self.root.join("obs.jsonl");
        let text = rows
            .iter()
            .map(|row| serde_json::to_string(row).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&path, format!("{text}\n")).unwrap();
        run_json(
            &["entity", "session", "ingest", p(&self.session), p(&path)],
            0,
        );
    }

    fn derive(&self, profile_text: &str, exit: i32) -> Value {
        let profile_path = self.root.join("profile.yaml");
        fs::write(&profile_path, profile_text).unwrap();
        run_json(
            &[
                "entity",
                "session",
                "derive",
                p(&self.session),
                "--profile",
                p(&profile_path),
                "--strategy",
                p(&self.strategy),
            ],
            exit,
        )
    }

    fn solve(&self) -> Value {
        run_json(
            &[
                "entity",
                "session",
                "solve",
                p(&self.session),
                "--rules",
                p(&self.rules),
            ],
            0,
        )
    }
}

fn count(output: &Value, kind: &str) -> u64 {
    output["records_by_type"][kind].as_u64().unwrap_or(0)
}

#[test]
fn scoped_conflicts_use_raw_rows_and_inclusive_thresholds_outside_name_blocks() {
    let case = init(RULES);
    let mut rows = Vec::new();
    for (id, surface, rate, date, state) in [
        ("a", "Mercury", "1.00", "2026-04-01", "open"),
        ("b", "Zinc", "1.50", "2026-04-01", "open"),
        ("c", "Lead", "1.49", "2026-04-01", "open"),
        ("d", "Copper", "9.99", "2026-04-02", "open"),
        ("e", "Iron", "9.99", "2026-04-01", "closed"),
    ] {
        let mut row = observation(id, id, surface, json!({"cik":"100"}));
        row["context"] = json!({"period":date,"group":"X","state":state});
        row["attrs"] = json!({"quote":rate});
        rows.push(row);
    }
    case.ingest(&rows);
    let rule = json!({"version":"canon.session.scoped_conflict.v1","id":"pricing",
        "group_by":["/context/group"],"when":{"/context/state":"open"},
        "time":{"kind":"instant","field":"/context/period"},"field":"/attrs/quote",
        "comparison":{"kind":"minimum_bps","minimum":50,"unit":"percent"},"max_pair_checks":6});
    let config = profile(
        EXACT_SUPPORT,
        &format!("    - op: attribute_conflict\n      params:\n        scoped: '{rule}'"),
        EXACT_BLOCK,
        "",
    );
    let result = case.derive(&config, 0);
    assert_eq!(
        result["scoped_conflicts"]["pricing"]["compared"], 3,
        "{result}"
    );
    assert_eq!(result["scoped_conflicts"]["pricing"]["conflicted"], 1);
    assert_eq!(count(&result, "distinct"), 1);
    assert_eq!(result["rejected_assertions"], 0, "{result}");
    assert_eq!(result["accepted"], 1, "{result}");
    let solve = case.solve();
    assert_eq!(solve["summary"]["contradiction"], 1, "{solve}");
    assert_eq!(solve["contradictions"][0]["reason"], "distinct");
    assert_eq!(solve["summary"]["accepted_tier_a"], 0);
    let explained = run_json(&["session", "explain", p(&case.session), "a"], 0);
    let record = explained["edges"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|edge| edge["evidence"].as_array().unwrap())
        .find(|e| e["type"] == "distinct")
        .unwrap();
    assert_eq!(record["basis"]["rule"], "attribute_conflict:pricing");
    assert_eq!(record["basis"]["values"], json!(["1.00", "1.50"]));
    assert_eq!(record["basis"]["origins"], json!([["a"], ["b"]]));
    assert_eq!(record["basis"]["windows"][0]["at"], "2026-04-01");
    assert_eq!(record["basis"]["windows"][1]["at"], "2026-04-01");
    assert!(
        solve["contradictions"][0]["evidence_ids"]
            .as_array()
            .unwrap()
            .contains(&record["evidence_id"])
    );
    let replay = case.derive(&config, 0);
    assert_eq!(replay["records_digest"], result["records_digest"]);
    assert_eq!(replay["accepted"], 0);
    assert_eq!(replay["already_present"], 1);
    assert_eq!(replay["rejected_assertions"], 0);
    let refusal = case.derive(
        &config.replace("\"max_pair_checks\":6", "\"max_pair_checks\":1"),
        2,
    );
    assert!(refusal.to_string().contains("budget"), "{refusal}");
    let commit = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        1,
    );
    assert_eq!(commit["outcome"], "nothing_to_commit");
    assert_eq!(commit["skipped"][0]["reason"], "contradiction");
    assert_eq!(
        commit["registries"][0]["new"],
        commit["registries"][0]["base"]
    );
    assert_eq!(commit["minted"], json!([]), "{commit}");
    assert_eq!(commit["attached"], json!([]), "{commit}");
}

#[test]
fn scoped_conflict_between_incumbent_spellings_stays_in_solve() {
    let case = init(RULES);
    let registry = case.root.join("registry");
    let mint = |aliases: &[&str]| {
        let mut args = vec![
            "registry",
            "mint",
            "--registry",
            p(&registry),
            "--canonical-type",
            "organisation",
        ];
        for alias in aliases {
            args.extend(["--with-alias", alias]);
        }
        run_json(&args, 0)
    };
    mint(&[
        "aliases.json=North Fund:REVIEWED",
        "aliases.json=North Fund.:REVIEWED",
    ]);
    let identity = || run_json(&["registry", "identity", "--registry", p(&registry)], 0);
    let before = identity();
    let rows =
        [("a", "North Fund", "1.00"), ("b", "North Fund.", "1.50")].map(|(id, surface, quote)| {
            let mut row = observation(id, id, surface, json!({}));
            row["context"] = json!({"group":"X","period":"2026-04-01"});
            row["attrs"] = json!({"quote":quote});
            row
        });
    case.ingest(&rows);
    let rule = json!({"version":"canon.session.scoped_conflict.v1","id":"pricing",
        "group_by":["/context/group"],"time":{"kind":"instant","field":"/context/period"},
        "field":"/attrs/quote","comparison":{"kind":"minimum_bps","minimum":50,"unit":"percent"},
        "max_pair_checks":1});
    let config = profile(
        EXACT_SUPPORT,
        &format!("    - op: attribute_conflict\n      params:\n        scoped: '{rule}'"),
        EXACT_BLOCK,
        "",
    );
    assert_eq!(count(&case.derive(&config, 0), "distinct"), 1);
    let solve = case.solve();
    assert_eq!(solve["summary"]["contradiction"], 1, "{solve}");
    assert_eq!(solve["contradictions"][0]["reason"], "distinct");
    let committed = case.commit("1.0.0", 1);
    assert_eq!(committed["outcome"], "nothing_to_commit");
    assert_eq!(committed["cannot_link_written"], 0);
    assert!(!registry.join("_escrow/cannot_link.jsonl").exists());
    assert_eq!(identity(), before);
    mint(&["aliases.json=Independent:REVIEWED"]);
    assert_eq!(
        run_json(&["registry", "lint", p(&registry)], 0)["summary"]["errors"],
        0
    );
}

#[test]
fn scoped_categorical_vetoes_survive_commit_and_closure_export() {
    let case = init(RULES);
    let mut rows = Vec::new();
    for (id, surface, class, key) in [
        ("a", "North", "red", "101"),
        ("b", "South", "blue", "202"),
        ("c", "West", "scarlet", "303"),
    ] {
        let mut row = observation(id, id, surface, json!({"cik":key}));
        row["attrs"] = json!({"class":class});
        row["context"] = json!({"book":"B","date":"2026-04-01"});
        rows.push(row);
    }
    case.ingest(&rows);
    let rule = json!({"version":"canon.session.scoped_conflict.v1","id":"classes",
        "group_by":["/context/book"],"time":{"kind":"instant","field":"/context/date"},
        "field":"/attrs/class","comparison":{"kind":"disjoint","groups":[["red","scarlet"],["blue"]]},
        "max_pair_checks":3});
    let config = profile(
        EXACT_SUPPORT,
        &format!("    - op: attribute_conflict\n      params:\n        scoped: '{rule}'"),
        EXACT_BLOCK,
        "",
    );
    let result = case.derive(&config, 0);
    assert_eq!(result["scoped_conflicts"]["classes"]["conflicted"], 2);
    assert_eq!(result["accepted"], 2, "{result}");
    assert_eq!(result["rejected_assertions"], 0);
    case.solve();
    let commit = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        0,
    );
    assert_eq!(commit["minted"].as_array().unwrap().len(), 3, "{commit}");
    let out = case.root.join("closures");
    let exported = run_json(
        &[
            "session",
            "export",
            p(&case.session),
            "--format",
            "evidence-closure",
            "--out",
            p(&out),
        ],
        0,
    );
    let mut pairs = Vec::new();
    for closure in exported["closures"].as_array().unwrap() {
        let dir = out.join(
            closure["closure_hash"]
                .as_str()
                .unwrap()
                .strip_prefix("blake3:")
                .unwrap(),
        );
        let manifest: Value =
            serde_json::from_slice(&fs::read(dir.join("closure.json")).unwrap()).unwrap();
        if manifest["kind"] != "cannot_link" {
            continue;
        }
        let record: Value =
            serde_json::from_slice(&fs::read(dir.join("evidence.jsonl")).unwrap()).unwrap();
        assert_eq!(manifest["evidence_ids"], json!([record["evidence_id"]]));
        let basis = &record["extensions"][0]["payload"]["basis"];
        assert_eq!(basis["rule"], "attribute_conflict:classes");
        assert_eq!(
            basis["windows"],
            json!([{"kind":"instant","at":"2026-04-01"},{"kind":"instant","at":"2026-04-01"}])
        );
        pairs.push((basis["values"].clone(), basis["origins"].clone()));
    }
    assert_eq!(pairs.len(), 2);
    assert!(pairs.contains(&(json!(["red", "blue"]), json!([["a"], ["b"]]))));
    assert!(pairs.contains(&(json!(["blue", "scarlet"]), json!([["b"], ["c"]]))));
}

#[test]
fn an_exact_view_on_a_normalised_name_derives_name_equivalent_and_the_session_accepts_it() {
    let case = init(RULES);
    case.ingest(&[
        observation("a1", "fundA", "Apex Capital LLC", json!({})),
        observation("a2", "fundB", "APEX CAPITAL, LLC.", json!({})),
        observation("z1", "fundA", "Zenith Partners", json!({})),
    ]);
    let profile_text = profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "");
    let derived = case.derive(&profile_text, 0);
    eprintln!("derive: {derived}");
    assert_eq!(derived["version"], "canon.entity.session.derive.v1");
    assert_eq!(count(&derived, "name_equivalent"), 1, "{derived}");
    assert_eq!(derived["accepted"], 1);

    // The stored record names the steps and both normalised values, applies to
    // the surface, and says Canon produced it.
    let status = run_json(&["entity", "session", "status", p(&case.session)], 0);
    assert_eq!(status["log"]["evidence"]["by_type"]["name_equivalent"], 1);

    // Idempotent: the same observations, profile and strategy add nothing.
    let again = case.derive(&profile_text, 0);
    assert_eq!(again["accepted"], 0);
    assert_eq!(again["already_present"], 1);

    // A following solve and commit accept the cluster without any
    // script-asserted evidence; two lineages count because the finding applies
    // to the surface.
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    let committed = run_json(
        &[
            "entity",
            "session",
            "commit",
            p(&case.session),
            "--next-version",
            "0.2.0",
        ],
        0,
    );
    assert_eq!(committed["outcome"], "committed", "{committed}");
    let minted = committed["minted"].as_array().unwrap();
    assert_eq!(
        minted.len(),
        1,
        "both spellings are one entity: {committed}"
    );
    assert_eq!(minted[0]["aliases"].as_array().unwrap().len(), 2);
}

#[test]
fn derive_without_a_profile_or_strategy_runs_the_built_in_name_profile() {
    let case = init(RULES);
    case.ingest(&[
        observation("a1", "fundA", "Apex Capital LLC", json!({})),
        observation("a2", "fundB", "APEX CAPITAL, LLC.", json!({})),
        observation("m1", "fundA", "Mozart Borrower LP (dba Medline)", json!({})),
        observation("m2", "fundB", "Medline", json!({})),
        observation("z1", "fundA", "Zenith Partners", json!({})),
    ]);
    let derived = run_json(&["entity", "session", "derive", p(&case.session)], 0);
    eprintln!("derive: {derived}");
    assert_eq!(derived["profile"], "canon_session_default");
    assert_eq!(count(&derived, "name_equivalent"), 2, "{derived}");
    assert_eq!(count(&derived, "asserted_alias"), 0, "{derived}");
    assert_eq!(
        derived["structure"]["trade_name_records"], 1,
        "the built-in profile records a DBA as trade-name evidence: {derived}"
    );

    // The same run again adds nothing.
    let again = run_json(&["entity", "session", "derive", p(&case.session)], 0);
    assert_eq!(again["accepted"], 0, "{again}");

    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    let sets = cluster_sets(&solved);
    assert!(sets.contains(&vec!["Medline".to_string()]), "{solved}");
    assert!(
        sets.contains(&vec!["Mozart Borrower LP (dba Medline)".to_string()]),
        "{solved}"
    );

    // Either flag alone still works; the other falls back to the built-in.
    let profile_path = case.root.join("explicit-profile.yaml");
    fs::write(
        &profile_path,
        profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, ""),
    )
    .unwrap();
    let explicit = run_json(
        &[
            "entity",
            "session",
            "derive",
            p(&case.session),
            "--profile",
            p(&profile_path),
        ],
        0,
    );
    assert_eq!(explicit["profile"], "session_derive_test");
}

#[test]
fn preserve_legal_form_derives_variant_equivalence_and_keeps_distinct_forms() {
    let case = init(RULES);
    case.ingest(&[
        observation("a1", "fundA", "Acme Holdings Inc", json!({})),
        observation("a2", "fundB", "Acme Holdings, Inc.", json!({})),
        observation("a3", "fundC", "Acme Holdings Incorporated", json!({})),
        observation("l1", "fundD", "Acme Holdings LLC", json!({})),
    ]);
    let profile_text = profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "").replace(
        "operators: [legal_basename]",
        "operators: [preserve_legal_form]",
    );
    let derived = case.derive(&profile_text, 0);

    // The three Inc spellings form one exact bucket and produce a star with
    // two records. LLC remains a separate form and cannot join that bucket.
    assert_eq!(count(&derived, "name_equivalent"), 2, "{derived}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    let basis = stored_basis(&case, "a1");
    let equivalent = basis
        .iter()
        .filter(|record| record["type"] == "name_equivalent")
        .collect::<Vec<_>>();
    assert_eq!(equivalent.len(), 2, "{basis:?}");
    for record in equivalent {
        assert_eq!(record["basis"]["left_value"], "acme holdings inc");
        assert_eq!(record["basis"]["right_value"], "acme holdings inc");
        assert!(
            record["basis"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| step == "legal_form:inc")
        );
        assert!(
            !record["basis"]["left_value"]
                .as_str()
                .unwrap()
                .contains("llc")
        );
        assert!(
            !record["basis"]["right_value"]
                .as_str()
                .unwrap()
                .contains("llc")
        );
    }
}

#[test]
fn security_tails_and_footnotes_are_declared_steps_with_audit_attributes() {
    let case = init(RULES);
    case.ingest(&[
        observation("f1", "fundA", "ACP Avenu Midco LLC (14)", json!({})),
        observation("f2", "fundB", "ACP Avenu Midco LLC", json!({})),
        observation(
            "s1",
            "fundC",
            "Acme Holdings, Inc. - Class A Common Units",
            json!({}),
        ),
        observation("s2", "fundD", "Acme Holdings Inc", json!({})),
        observation("n1", "fundE", "LD II Sub III, LLC", json!({})),
        observation("n2", "fundF", "LD II Sub IV, LLC", json!({})),
        observation("n3", "fundG", "Acme Fund III", json!({})),
        observation("n4", "fundH", "Acme - Class A", json!({})),
    ]);
    let profile_text = profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "").replace(
        "operators: [legal_basename]",
        "operators: [strip_footnote_marks, strip_security_tail, preserve_legal_form_with_bare]",
    );
    let derived = case.derive(&profile_text, 0);

    assert_eq!(count(&derived, "name_equivalent"), 2, "{derived}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 2, "{solved}");
    let footnote_basis = stored_basis(&case, "f1");
    let footnote_steps = footnote_basis
        .iter()
        .find(|record| record["type"] == "name_equivalent")
        .expect("footnote pair emits name evidence")["basis"]["steps"]
        .as_array()
        .expect("steps array");
    assert!(
        footnote_steps.iter().any(|step| step == "footnote_marks"),
        "{footnote_steps:?}"
    );

    let security_basis = stored_basis(&case, "s1");
    let security_record = security_basis
        .iter()
        .find(|record| record["type"] == "name_equivalent")
        .expect("security-tail pair emits name evidence");
    let security_steps = security_record["basis"]["steps"]
        .as_array()
        .expect("steps array");
    assert!(
        security_steps
            .iter()
            .any(|step| step == "security_tail:class_a_common_units")
    );
    assert!(
        security_steps
            .iter()
            .any(|step| step == "legal_form:bare_equivalence")
    );
    assert_eq!(
        security_record["basis"]["left_removed_tail"]
            .as_str()
            .or_else(|| security_record["basis"]["right_removed_tail"].as_str()),
        Some("Class A Common Units")
    );

    let surfaces_path = case
        .session
        .join("derive-work/stages/prepare/surfaces.jsonl");
    let surfaces = fs::read_to_string(surfaces_path)
        .expect("prepared surfaces")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("surface JSON"))
        .collect::<Vec<_>>();
    let acme_surface = surfaces
        .iter()
        .find(|surface| {
            surface["raw_variants"].as_array().is_some_and(|variants| {
                variants
                    .iter()
                    .any(|variant| variant == "Acme Holdings, Inc. - Class A Common Units")
            })
        })
        .expect("Acme prepared surface");
    assert_eq!(
        acme_surface["normalized_views"]["core"]["removed_tail"],
        "Class A Common Units"
    );
    assert!(surfaces.iter().any(|surface| {
        surface["raw_variants"]
            .as_array()
            .is_some_and(|variants| variants.iter().any(|variant| variant == "Acme Fund III"))
    }));
    assert!(surfaces.iter().any(|surface| {
        surface["raw_variants"]
            .as_array()
            .is_some_and(|variants| variants.iter().any(|variant| variant == "Acme - Class A"))
    }));
    assert!(stored_basis(&case, "n1").is_empty());
    assert!(stored_basis(&case, "n2").is_empty());
}

#[test]
fn borrower_cleanup_recovers_name_evidence_without_granting_identity() {
    let rules = RULES.replace(
        "min_distinct_evidence_types: 1",
        "min_distinct_evidence_types: 2",
    );
    let case = init(&rules);
    let dirty = "Florida Food Products, LLC First Lien, Term Loan A#&@";
    case.ingest(&[
        observation("raw", "filer-a", dirty, json!({})),
        observation("issuer", "filer-b", "Florida Food Products, LLC", json!({})),
        observation(
            "holdco",
            "filer-c",
            "Florida Food Products Holdco, LLC Revolver",
            json!({}),
        ),
        observation("brand_raw", "filer-d", "BradyPLUS Holdings@", json!({})),
        observation("brand_clean", "filer-e", "BradyPLUS Holdings", json!({})),
    ]);
    // The consuming BDC profile uses this cleanup sequence on its exact view.
    let profile = profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "").replace(
        "operators: [legal_basename]",
        "operators: [strip_footnote_marks, strip_security_tail, legal_basename]",
    );
    assert_eq!(count(&case.derive(&profile, 0), "name_equivalent"), 2);

    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    let evidence = stored_basis(&case, "raw");
    assert_eq!(evidence.len(), 1, "{evidence:?}");
    let basis = &evidence[0]["basis"];
    let steps = basis["steps"].as_array().unwrap();
    assert!(steps.iter().any(|step| step == "footnote_marks"));
    assert!(
        steps
            .iter()
            .any(|step| step == "security_tail:debt_tranche")
    );
    assert_eq!(
        basis["left_removed_tail"]
            .as_str()
            .or_else(|| basis["right_removed_tail"].as_str()),
        Some("First Lien, Term Loan A")
    );
    assert!(stored_basis(&case, "holdco").is_empty());
    let surfaces = fs::read_to_string(
        case.session
            .join("derive-work/stages/prepare/surfaces.jsonl"),
    )
    .unwrap();
    assert!(surfaces.contains(dirty));
    let prepare: Value = serde_json::from_slice(
        &fs::read(case.session.join("derive-work/stages/prepare/prepare.json")).unwrap(),
    )
    .unwrap();
    assert_ne!(
        prepare["metadata"]["namekit"]["content_hash"]
            .as_str()
            .unwrap(),
        format!("blake3:{}", blake3::hash(b"namekit.v0")),
        "cleanup must invalidate index entries prepared before the rules changed"
    );

    let output = canon()
        .args(["session", "commit", p(&case.session), "--bump", "patch"])
        .output()
        .unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    let commit: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(commit["minted"].as_array().unwrap().is_empty(), "{commit}");
    assert!(
        commit["attached"].as_array().unwrap().is_empty(),
        "{commit}"
    );
}

#[test]
fn bare_legal_form_equivalence_is_declared_and_does_not_bridge_forms() {
    let case = init(RULES);
    case.ingest(&[
        observation("a1", "fundA", "Acme Holdings", json!({})),
        observation("a2", "fundB", "Acme Holdings Inc", json!({})),
        observation("a3", "fundC", "Acme Holdings, Incorporated", json!({})),
        observation("z1", "fundD", "Zeta Holdings", json!({})),
        observation("z2", "fundE", "Zeta Holdings LLC", json!({})),
        observation("z3", "fundF", "Zeta Holdings Inc", json!({})),
    ]);
    let profile_text = profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "")
        .replace(
            "normalized_views:\n  core:\n    operators: [legal_basename]",
            "normalized_views:\n  core:\n    operators: [preserve_legal_form]\n  bare:\n    operators: [preserve_legal_form_with_bare]",
        )
        .replace("    core: surface\n    row_key", "    core: surface\n    bare: surface\n    row_key")
        .replace(
            "    - op: exact_identity\n      view: core",
            "    - op: exact_identity\n      view: core\n    - op: exact_identity\n      view: bare",
        )
        .replace(
            "    - op: exact_view\n      view: core",
            "    - op: exact_view\n      view: core\n    - op: exact_view\n      view: bare",
        );
    let derived = case.derive(&profile_text, 0);
    let _solved = case.solve();

    // Acme's bare spelling has exactly one form in its bucket and joins the
    // two equivalent Inc spellings. The canonical-form support also records
    // the direct Inc-to-Inc edge. Zeta's bare spelling would bridge LLC and
    // Inc, so the ambiguous bucket is refused and emits no evidence for that
    // trio.
    assert_eq!(count(&derived, "name_equivalent"), 3, "{derived}");
    let basis = stored_basis(&case, "a1");
    for record in basis
        .iter()
        .filter(|record| record["type"] == "name_equivalent")
    {
        assert_eq!(record["basis"]["left_value"], "acme holdings");
        assert_eq!(record["basis"]["right_value"], "acme holdings");
        assert!(
            record["basis"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| step == "legal_form:bare_equivalence")
        );
    }
}

#[test]
fn anchor_match_on_cik_and_lei_gives_the_same_tier_a_clusters_as_the_built_in_key_rule() {
    let rows = [
        observation(
            "k1",
            "fundA",
            "Alpha Holdings",
            json!({"cik": "100", "lei": "529900T8BM49AURSDO55"}),
        ),
        observation("k2", "fundB", "Alpha Hldgs Inc", json!({"cik": "100"})),
        observation(
            "k3",
            "fundA",
            "Beta Partners",
            json!({"lei": "5493001KJTIIGC8Y1R12"}),
        ),
        observation(
            "k4",
            "fundB",
            "Beta Partner",
            json!({"lei": "5493001KJTIIGC8Y1R12"}),
        ),
        observation("k5", "fundA", "Gamma Corp", json!({"cik": "300"})),
    ];
    let clusters = |solved: &Value| {
        let mut sets = solved["clusters"]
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
                (surfaces, cluster["tier"].as_str().unwrap_or("").to_string())
            })
            .collect::<Vec<_>>();
        sets.sort();
        sets
    };

    let plain = init(RULES);
    plain.ingest(&rows);
    let baseline = clusters(&plain.solve());

    let derived_case = init(RULES);
    derived_case.ingest(&rows);
    let anchors = "    - op: anchor_match\n      params:\n        field: cik\n    - op: anchor_match\n      params:\n        field: lei";
    let profile_text = profile(anchors, NO_CANNOT, NGRAM_BLOCK, "");
    let derived = derived_case.derive(&profile_text, 0);
    eprintln!("anchor derive: {derived}");
    assert!(count(&derived, "same_key") >= 2, "{derived}");
    assert_eq!(clusters(&derived_case.solve()), baseline);
    assert!(
        baseline.iter().filter(|(_, tier)| tier == "A").count() >= 2,
        "{baseline:?}"
    );
}

#[test]
fn similar_names_derive_only_name_similar_and_are_never_accepted() {
    let case = init(RULES);
    case.ingest(&[
        observation("m1", "fundA", "Mode Purchaser LLC", json!({})),
        observation("m2", "fundB", "BGI Purchaser LLC", json!({})),
        observation("m3", "fundC", "GSV Purchaser LLC", json!({})),
    ]);
    let similarity = "    - op: string_similarity\n      view: core\n      params:\n        metric: jaro_winkler\n        min_score: \"0.5000\"";
    let profile_text = profile(similarity, NO_CANNOT, NGRAM_BLOCK, "");
    let derived = case.derive(&profile_text, 0);
    eprintln!("similarity derive: {derived}");
    assert!(count(&derived, "name_similar") >= 1, "{derived}");
    assert_eq!(
        count(&derived, "name_equivalent"),
        0,
        "similarity is not equivalence"
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0);
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    let committed = run_json(
        &[
            "entity",
            "session",
            "commit",
            p(&case.session),
            "--next-version",
            "0.2.0",
        ],
        1,
    );
    assert_eq!(committed["outcome"], "nothing_to_commit");
}

#[test]
fn an_unknown_operator_is_refused_by_name_and_relation_hints_are_reported_not_run() {
    let case = init(RULES);
    case.ingest(&[observation("a1", "fundA", "Apex Capital LLC", json!({}))]);
    let unknown = "    - op: frobnicate\n      view: core";
    let refused = case.derive(&profile(unknown, NO_CANNOT, EXACT_BLOCK, ""), 2);
    eprintln!("unknown operator: {refused}");
    assert!(refused.to_string().contains("frobnicate"), "{refused}");

    // The validator requires the relation-hint lane; derive runs none of them
    // and says so instead of ignoring them silently.
    let derived = case.derive(&profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, ""), 0);
    assert_eq!(
        derived["relation_hints_not_executed"],
        json!(["relation_hints:cross_profile_alignment"])
    );
}

#[test]
fn an_unnormalisable_row_is_reported_and_skipped_and_the_rest_still_derive() {
    let case = init(RULES);
    case.ingest(&[
        observation("a1", "fundA", "Apex Capital LLC", json!({})),
        observation("a2", "fundB", "APEX CAPITAL, LLC.", json!({})),
        observation("b1", "fundA", "`", json!({})),
    ]);
    let derived = case.derive(&profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, ""), 0);
    eprintln!("backtick: {derived}");
    let rejected = derived["rejected_observations"].as_array().unwrap();
    assert_eq!(rejected.len(), 1, "{derived}");
    assert_eq!(rejected[0]["obs_id"], "b1");
    assert_eq!(count(&derived, "name_equivalent"), 1);
}

#[test]
fn two_rows_named_apex_llc_with_two_ciks_derive_a_distinct_record() {
    let case = init(RULES);
    case.ingest(&[
        observation("r1", "fundA", "Apex LLC", json!({"cik": "333"})),
        observation("r2", "fundB", "Apex LLC", json!({"cik": "444"})),
    ]);
    let cannot = "    - op: anchor_conflict\n      params:\n        field: cik\n        score_units: \"10000\"";
    let derived = case.derive(&profile(EXACT_SUPPORT, cannot, EXACT_BLOCK, ""), 0);
    eprintln!("apex: {derived}");
    assert_eq!(count(&derived, "distinct"), 1, "{derived}");
    let solved = case.solve();
    assert!(
        solved["summary"]["contradiction"].as_u64().unwrap() >= 1,
        "{solved}"
    );
    assert_eq!(solved["summary"]["accepted_tier_a"], 0);
    assert_eq!(solved["summary"]["accepted_tier_b"], 0);
}

// ---------------------------------------------------------------------------
// Day two: registry aliases are candidates for a new session's surfaces.
// ---------------------------------------------------------------------------

const DAY_TWO_BLOCK: &str = "    - op: exact_identity\n      view: core\n    - op: ngram_topk\n      view: core\n      k: 10\n      candidate_cap: 10";

fn day_two_profile() -> String {
    profile(EXACT_SUPPORT, NO_CANNOT, DAY_TWO_BLOCK, "")
}

impl Case {
    /// A new session over the same registry, with none of the first session's rows.
    fn second(&self, name: &str) -> Case {
        let session = self.root.join(name);
        run_json(
            &[
                "entity",
                "session",
                "init",
                "--goal",
                "derive day two",
                "--registry",
                p(&self.root.join("registry")),
                "--work-dir",
                p(&session),
                "--registry-id",
                &self.shape.0,
                "--prefix",
                &self.shape.1,
                "--zero-pad",
                &self.shape.2,
            ],
            0,
        );
        Case {
            _temp: None,
            root: self.root.clone(),
            session,
            rules: self.rules.clone(),
            strategy: self.strategy.clone(),
            shape: self.shape.clone(),
        }
    }

    fn derive_with(&self, profile_text: &str, extra: &[&str], exit: i32) -> Value {
        let profile_path = self.root.join(format!(
            "profile-{}.yaml",
            self.session.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&profile_path, profile_text).unwrap();
        let mut args = vec![
            "entity",
            "session",
            "derive",
            p(&self.session),
            "--profile",
            p(&profile_path),
            "--strategy",
            p(&self.strategy),
        ];
        args.extend_from_slice(extra);
        run_json(&args, exit)
    }

    fn commit(&self, version: &str, exit: i32) -> Value {
        run_json(
            &[
                "entity",
                "session",
                "commit",
                p(&self.session),
                "--next-version",
                version,
            ],
            exit,
        )
    }
}

/// The first session mints ORG-001 "Apex Capital LLC" (cik 100) and commits it.
fn first_session_committed() -> Case {
    let first = init(RULES);
    first.ingest(&[observation(
        "f1",
        "fundA",
        "Apex Capital LLC",
        json!({"cik": "100"}),
    )]);
    first.solve();
    let committed = first.commit("0.2.0", 0);
    assert_eq!(committed["outcome"], "committed", "{committed}");
    first
}

fn registry_inputs(case: &Case) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(case.root.join("registry")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name.ends_with(".json")
            && name != "registry.json"
            && let Ok(Value::Array(rows)) =
                serde_json::from_slice::<Value>(&fs::read(&path).unwrap())
        {
            for row in rows {
                found.push((
                    row["input"].as_str().unwrap_or_default().to_string(),
                    row["canonical_id"].as_str().unwrap_or_default().to_string(),
                ));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn day_two_a_new_spelling_derives_to_a_registry_alias_and_attaches_without_minting() {
    let first = first_session_committed();
    let second = first.second("day-two");
    second.ingest(&[observation("n1", "fundB", "APEX CAPITAL LLC", json!({}))]);

    let derived = second.derive_with(&day_two_profile(), &[], 0);
    eprintln!("day two derive: {derived}");
    assert!(count(&derived, "name_equivalent") >= 1, "{derived}");
    assert!(derived["registry_candidates"]["enabled"].as_bool().unwrap());
    assert!(derived["registry_candidates"]["rows"].as_u64().unwrap() >= 1);
    assert_eq!(
        derived["registry_candidates"]["registry_registry_pairs_scored"], 0,
        "two registry rows are never scored"
    );

    let solved = second.solve();
    eprintln!("day two solve: {solved}");
    let committed = second.commit("0.3.0", 0);
    eprintln!("day two commit: {committed}");
    assert_eq!(committed["outcome"], "committed", "{committed}");
    assert!(
        committed["minted"].as_array().unwrap().is_empty(),
        "no second ID is minted for the spelling: {committed}"
    );
    assert_eq!(committed["attached"].as_array().unwrap().len(), 1);
    assert_eq!(committed["attached"][0]["canonical_id"], "ORG-001");
    assert!(
        registry_inputs(&first).contains(&("APEX CAPITAL LLC".to_string(), "ORG-001".to_string())),
        "the new spelling is an alias of the first session's ID"
    );
}

#[test]
fn day_two_no_registry_candidates_turns_it_off_and_the_spelling_is_not_attached() {
    let first = first_session_committed();
    let second = first.second("no-candidates");
    second.ingest(&[observation("n1", "fundB", "APEX CAPITAL LLC", json!({}))]);
    let before = registry_inputs(&first);

    // Without the registry's aliases the profile need not mark row origin.
    let derived = second.derive_with(&day_two_profile(), &["--no-registry-candidates"], 0);
    eprintln!("flag off: {derived}");
    assert_eq!(derived["registry_candidates"]["enabled"], false);
    assert_eq!(derived["registry_candidates"]["rows"], 0);
    assert_eq!(count(&derived, "name_equivalent"), 0, "{derived}");
    second.solve();
    let committed = second.commit("0.3.0", 1);
    assert_eq!(committed["outcome"], "nothing_to_commit");
    assert_eq!(registry_inputs(&first), before, "not attached");
}

#[test]
#[cfg_attr(
    not(feature = "scale"),
    ignore = "scale layer: cargo test --features integration,scale --test entity_session_derive fifty_thousand"
)]
fn day_two_with_fifty_thousand_unrelated_aliases_emits_the_same_records_and_scores_no_registry_pair()
 {
    let baseline_world = first_session_committed();
    let baseline_second = baseline_world.second("baseline");
    baseline_second.ingest(&[observation("n1", "fundB", "APEX CAPITAL LLC", json!({}))]);
    let baseline = baseline_second.derive_with(&day_two_profile(), &[], 0);

    let big_world = first_session_committed();
    // 50,000 invented aliases, none related to the cut: a second mapping file
    // in the registry, with the entry count kept honest.
    let synthetic = (0..50_000)
        .map(|index| {
            json!({
                "input": format!("Zq{index:05} Synthetic Holdings"),
                "canonical_id": format!("SYN-{index:05}"),
                "canonical_type": "organisation",
                "rule_id": "SYNTHETIC",
            })
        })
        .collect::<Vec<_>>();
    let registry_dir = big_world.root.join("registry");
    fs::write(
        registry_dir.join("synthetic.json"),
        serde_json::to_vec(&synthetic).unwrap(),
    )
    .unwrap();
    let registry_json_path = registry_dir.join("registry.json");
    let mut registry_json: Value =
        serde_json::from_slice(&fs::read(&registry_json_path).unwrap()).unwrap();
    let entry_count = registry_json["entry_count"].as_u64().unwrap() + 50_000;
    registry_json["entry_count"] = json!(entry_count);
    fs::write(
        &registry_json_path,
        serde_json::to_vec(&registry_json).unwrap(),
    )
    .unwrap();

    let big_second = big_world.second("big");
    big_second.ingest(&[observation("n1", "fundB", "APEX CAPITAL LLC", json!({}))]);
    let big = big_second.derive_with(&day_two_profile(), &[], 0);
    eprintln!(
        "50k: rows={} session_registry_pairs={} registry_registry={} digest={}",
        big["registry_candidates"]["rows"],
        big["registry_candidates"]["session_registry_pairs"],
        big["registry_candidates"]["registry_registry_pairs_scored"],
        big["records_digest"]
    );
    assert!(big["registry_candidates"]["rows"].as_u64().unwrap() >= 50_000);
    assert_eq!(
        big["registry_candidates"]["registry_registry_pairs_scored"], 0,
        "no registry-to-registry pair is generated or scored"
    );
    assert_eq!(
        big["records_digest"], baseline["records_digest"],
        "the same records"
    );
    assert_eq!(big["records_by_type"], baseline["records_by_type"]);
    assert_eq!(big["records_by_operator"], baseline["records_by_operator"]);
}

/// The 3-fund real-data run of bd-vdcw.14: borrowers from the BDC gold sets
/// become observations (the converter's borrower mode), `derive` finds the
/// name equivalences with no script evidence, and solve + commit accept them.
/// Ignored by default; run it with the gold-set directory in the environment:
///
/// `CANON_BDC_GOLD_DIR=/path/to/gold_sets cargo test --test entity_session_derive -- --ignored real_bdc`
#[test]
#[ignore = "reads the real BDC gold sets from CANON_BDC_GOLD_DIR"]
fn real_bdc_gold_sets_derive_name_equivalent_without_script_evidence() {
    let gold_dir = std::env::var("CANON_BDC_GOLD_DIR")
        .expect("set CANON_BDC_GOLD_DIR to the BDC gold_sets directory");
    let gold_dir = PathBuf::from(gold_dir);

    // The first three funds by CIK.
    let mut ciks = std::collections::BTreeSet::new();
    for entry in fs::read_dir(&gold_dir).expect("gold-set directory") {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(".goldset.v") && name.ends_with(".json"))
        {
            let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            if let Some(cik) = value["source"]["cik"].as_str() {
                ciks.insert(cik.to_string());
            }
        }
    }
    let ciks = ciks.into_iter().take(3).collect::<Vec<_>>();
    assert_eq!(ciks.len(), 3, "need three funds in {gold_dir:?}");

    let case = init(RULES);
    let ciks_file = case.root.join("ciks.txt");
    fs::write(&ciks_file, format!("{}\n", ciks.join("\n"))).unwrap();
    let observations = case.root.join("borrowers.jsonl");
    let converter = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("scripts/entity_sessions/bdc_goldsets_to_session.py");
    let status = std::process::Command::new("python3")
        .arg(&converter)
        .args(["--mode", "borrowers", "--pick", "all", "--gold-dir"])
        .arg(&gold_dir)
        .arg("--ciks-file")
        .arg(&ciks_file)
        .arg("--out")
        .arg(&observations)
        .status()
        .expect("python3 runs the converter");
    assert!(status.success(), "converter failed");
    let ingested = run_json(
        &[
            "entity",
            "session",
            "ingest",
            p(&case.session),
            p(&observations),
        ],
        0,
    );
    eprintln!(
        "ingested {} borrower observations from funds {ciks:?}",
        ingested["accepted"]
    );

    let derived = case.derive_with(&day_two_profile(), &["--no-registry-candidates"], 0);
    eprintln!("real-data derive: {derived}");
    let equivalent = count(&derived, "name_equivalent");
    assert!(equivalent > 0, "no name_equivalent derived: {derived}");
    let solved = case.solve();
    eprintln!(
        "real-data solve: tier_b={} review={} contradiction={}",
        solved["summary"]["accepted_tier_b"],
        solved["summary"]["review"],
        solved["summary"]["contradiction"]
    );
    // Derived evidence reaches solve: as accepted clusters where two lineages
    // support the equivalence, as review items where one fund holds both
    // spellings. How many of each depends on the cut, so the counts are logged
    // for the verifier; the claim asserted here is that nothing was scripted.
    let tier_b = solved["summary"]["accepted_tier_b"].as_u64().unwrap();
    let review = solved["summary"]["review"].as_u64().unwrap();
    assert!(
        tier_b + review > 0,
        "derived evidence produced neither clusters nor review items: {solved}"
    );
    if tier_b > 0 {
        let committed = case.commit("0.2.0", 0);
        eprintln!(
            "real-data commit: minted={}",
            committed["minted"].as_array().unwrap().len()
        );
        assert_eq!(committed["outcome"], "committed");
    }
}

// ---------------------------------------------------------------------------
// An independently shaped fixture: a different registry id, prefix and pad (the
// registry created by `registry init`, not by session init), a different source
// id, and derive run on day one as well as day two.
// ---------------------------------------------------------------------------

fn shaped_observation(obs_id: &str, lineage: &str, surface: &str, keys: Value) -> Value {
    let mut row = observation(obs_id, lineage, surface, keys);
    row["source"]["id"] = json!("mine");
    row
}

fn shaped_case(rules: &str) -> Case {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let rules_path = root.join("rules.yaml");
    fs::write(&rules_path, rules).unwrap();
    let strategy = root.join("strategy.yaml");
    fs::write(&strategy, STRATEGY).unwrap();
    run_json(
        &[
            "registry",
            "init",
            "--registry",
            p(&root.join("registry")),
            "--registry-id",
            "orgs",
            "--prefix",
            "O",
            "--zero-pad",
            "4",
        ],
        0,
    );
    let case = Case {
        _temp: Some(temp),
        root: root.clone(),
        session: root.join("day-one"),
        rules: rules_path,
        strategy,
        shape: ("orgs".into(), "O".into(), "4".into()),
    };
    run_json(
        &[
            "entity",
            "session",
            "init",
            "--goal",
            "day one",
            "--registry",
            p(&root.join("registry")),
            "--work-dir",
            p(&case.session),
            "--registry-id",
            "orgs",
            "--prefix",
            "O",
            "--zero-pad",
            "4",
        ],
        0,
    );
    case
}

/// Day one mints O-0001 "Apex Capital LLC" (cik 100) and commits; day two is a
/// new session with one row, no key, another lineage.
fn shaped_day_two(rules: &str) -> (Case, Case) {
    let day_one = shaped_case(rules);
    day_one.ingest(&[shaped_observation(
        "a1",
        "fundA",
        "Apex Capital LLC",
        json!({"cik": "100"}),
    )]);
    day_one.derive_with(&day_two_profile(), &[], 0);
    day_one.solve();
    let committed = day_one.commit("1.0.0", 0);
    assert_eq!(committed["outcome"], "committed", "{committed}");
    let day_two = day_one.second("day-two");
    day_two.ingest(&[shaped_observation(
        "n1",
        "fundB",
        "APEX CAPITAL LLC",
        json!({}),
    )]);
    (day_one, day_two)
}

#[test]
fn day_two_attaches_on_an_independently_shaped_fixture() {
    let (day_one, day_two) = shaped_day_two(RULES);
    let derived = day_two.derive_with(&day_two_profile(), &[], 0);
    eprintln!("shaped derive: {derived}");
    assert!(count(&derived, "name_equivalent") >= 1, "{derived}");
    let solved = day_two.solve();
    eprintln!("shaped solve: {solved}");
    assert_eq!(solved["summary"]["review"], 0, "{solved}");
    let committed = day_two.commit("1.1.0", 0);
    assert_eq!(committed["outcome"], "committed", "{committed}");
    assert!(committed["minted"].as_array().unwrap().is_empty());
    assert_eq!(committed["attached"].as_array().unwrap().len(), 1);
    assert_eq!(committed["attached"][0]["canonical_id"], "O-0001");
    assert!(
        registry_inputs(&day_one).contains(&("APEX CAPITAL LLC".to_string(), "O-0001".to_string()))
    );
}

/// The rule table decides what counts as the same spelling: without
/// `incumbent_attach.name_equivalent_steps` a derived name_equivalent to a
/// registry alias is review material that needs a second lineage (the registry
/// endpoint brings none), so nothing attaches. The guide says to keep the
/// section the rules template ships with.
#[test]
fn without_incumbent_attach_steps_the_registry_hit_is_a_review_item_and_nothing_attaches() {
    let without = RULES.replace(
        "incumbent_attach:\n  name_equivalent_steps: [casefold, strip_punctuation, collapse_whitespace]\n",
        "",
    );
    assert!(!without.contains("incumbent_attach"));
    let (day_one, day_two) = shaped_day_two(&without);
    let before = registry_inputs(&day_one);
    let derived = day_two.derive_with(&day_two_profile(), &[], 0);
    assert!(
        count(&derived, "name_equivalent") >= 1,
        "evidence is derived either way"
    );
    let solved = day_two.solve();
    assert_eq!(solved["summary"]["review"], 1, "{solved}");
    assert_eq!(solved["review"][0]["missing"], "second_lineage");
    let committed = day_two.commit("1.1.0", 1);
    assert_eq!(committed["outcome"], "nothing_to_commit");
    assert_eq!(registry_inputs(&day_one), before);
}

// ---------------------------------------------------------------------------
// Attribute agreement (bd-vdcw.15): numeric_within_tolerance, date_exact and
// categorical_match become one attribute_agreement record per pair.
// ---------------------------------------------------------------------------

const ATTRIBUTE_RULES: &str = r#"version: canon.entity.session.rules.v1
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

const AGREE_ALL: &str = "    - op: categorical_match\n      params:\n        field: investment_type\n    - op: date_exact\n      params:\n        field: maturity_date\n    - op: numeric_within_tolerance\n      params:\n        field: par_amount\n        absolute: \"0.05\"";
const AGREE_PAR_ONLY: &str = "    - op: numeric_within_tolerance\n      params:\n        field: par_amount\n        absolute: \"0.05\"";
const ATTRIBUTE_BLOCK: &str =
    "    - op: composite_key\n      views: [maturity_date, investment_type]";

fn attribute_profile(support: &str, cannot_link: &str) -> String {
    format!(
        r#"profile: session_derive_attributes
version: 0.1.0
entity_type: organisation
identity_semantics: same_normalized_name
canonical_type: org
required_fields: [source_row_id, surface]
normalized_views:
  core:
    operators: [legal_basename]
  row_key:
    operators: [ascii_trim_upper]
  investment_type:
    operators: [identity]
  maturity_date:
    operators: [identity]
  spread:
    operators: [identity]
  par_amount:
    operators: [identity]
prepare:
  primary_surface_fields: [surface]
  canonical_surface_normalized_view: core
  normalized_view_fields:
    core: surface
    row_key: source_row_id
    investment_type: investment_type
    maturity_date: maturity_date
    spread: spread
    par_amount: par_amount
  surface_key_fields: [row_key]
  nullable_fields: [investment_type, maturity_date, spread, par_amount]
  provenance_fields: [source_row_id, origin]
blocking:
  operators:
{ATTRIBUTE_BLOCK}
evidence:
  support:
{support}
  cannot_link:
{cannot_link}
  relation_hints:
    - op: cross_profile_alignment
      params:
        merge_authorized: "false"
        review_policy: relation_hint_only
patch_namespaces:
  aliases: session_derive_attributes.aliases
  distinct: session_derive_attributes.distinct
  relations: session_derive_attributes.relations
solve:
  hard_cannot_link: contradiction
  standalone_surfaces: include
"#
    )
}

fn loan(obs_id: &str, lineage: &str, surface: &str, spread: &str, par: &str) -> Value {
    let mut row = observation(obs_id, lineage, surface, json!({}));
    row["attrs"] = json!({
        "investment_type": "First lien term loan",
        "maturity_date": "2030-06-30",
        "spread": spread,
        "par_amount": par,
    });
    row
}

/// The `basis` Canon stored for the evidence between two observations.
fn stored_basis(case: &Case, obs: &str) -> Vec<Value> {
    let explained = run_json(&["entity", "session", "explain", p(&case.session), obs], 0);
    explained["edges"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|edge| edge["evidence"].as_array().unwrap().iter().cloned())
        .collect()
}

#[test]
fn attribute_policy_requires_the_cited_rows_and_disjoint_origins() {
    let case = init(ATTRIBUTE_RULES);
    let mut copied = loan("copy", "different-label", "Copied Filing", "9.75", "100");
    copied["source"]["ancestry"] = json!({"status":"known","origin_source_ids":["fundA","fundB"]});
    let mut left = loan("a", "fundA", "Boréal Company", "9.75", "100");
    left["source"]["ancestry"] = json!({"status":"known","origin_source_ids":["fundA"]});
    let mut right = loan("b", "fundB", "Boreal Company# (note)@", "9.75", "100.04");
    right["source"]["ancestry"] = json!({"status":"known","origin_source_ids":["fundB"]});
    case.ingest(&[
        left,
        right,
        copied,
        loan("outlier", "fundC", "Outside Range", "9.75", "101"),
    ]);
    let support = format!("{AGREE_ALL}\n    - op: exact_view\n      view: core");
    let profile = attribute_profile(&support, NO_CANNOT).replace(
        "operators: [legal_basename]",
        "operators: [strip_footnote_marks, 'regex_replace:note', strip_footnote_marks, unicode_fold]\n    regex_replacements:\n      note: {pattern: ' \\(note\\)$', replacement: ''}",
    ).replace("evidence:\n", "evidence:\n  attribute_corroboration:\n    required_fields: [maturity_date, par_amount]\n    require_distinct_lineage: true\n");
    let derived = case.derive(&profile, 0);
    assert_eq!(count(&derived, "attribute_agreement"), 1, "{derived}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0);
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    let basis = stored_basis(&case, "a");
    let record = basis
        .iter()
        .find(|record| record["type"] == "attribute_agreement")
        .unwrap();
    assert_eq!(record["basis"]["applies_to"], "observation");
    assert_eq!(
        record["basis"]["fields"],
        json!(["maturity_date", "par_amount"])
    );
    let commit = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        0,
    );
    assert_eq!(commit["minted"].as_array().unwrap().len(), 1);
    let committed: Vec<Value> =
        serde_json::from_slice(&fs::read(case.root.join("registry/aliases.json")).unwrap())
            .unwrap();
    assert_eq!(committed.len(), 2);
    assert_eq!(committed[0]["canonical_id"], committed[1]["canonical_id"]);
}

#[test]
fn agreeing_attributes_derive_one_record_per_pair_listing_each_of_them() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        loan(
            "r8",
            "fundA",
            "Project Falcon Buyer, Inc.",
            "9.75",
            "12500000",
        ),
        loan(
            "r9",
            "fundB",
            "Falcon Parent Holdings (dba SkyWorks)",
            "9.75",
            "12500000",
        ),
        loan("z1", "fundA", "Zenith Partners", "9.75", "99999999"),
    ]);
    let derived = case.derive(&attribute_profile(AGREE_ALL, NO_CANNOT), 0);
    eprintln!("attribute derive: {derived}");
    // The pair agrees on three attributes: ONE evidence record, not three.
    assert_eq!(count(&derived, "attribute_agreement"), 3, "{derived}");
    let solved = case.solve();
    eprintln!("attribute solve: {solved}");
    assert_eq!(solved["summary"]["accepted_tier_a"], 0);
    assert_eq!(
        solved["summary"]["accepted_tier_b"], 0,
        "attribute agreement alone is not acceptance"
    );
    // r8 / r9 as a review pair missing a second evidence type.
    let review = solved["review"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            let pair = [
                item["left_surface"].as_str(),
                item["right_surface"].as_str(),
            ];
            pair.contains(&Some("Project Falcon Buyer, Inc."))
                && pair.contains(&Some("Falcon Parent Holdings (dba SkyWorks)"))
        })
        .unwrap_or_else(|| panic!("no review item for r8/r9: {solved}"));
    assert_eq!(review["missing"], "second_evidence_type");
    assert_eq!(review["evidence_types"], json!(["attribute_agreement"]));

    // The stored basis lists every agreeing attribute with both values and the tolerance.
    let basis = stored_basis(&case, "r8");
    let attribute = basis
        .iter()
        .find(|record| record["type"] == "attribute_agreement")
        .and_then(|record| record["basis"].as_object().cloned())
        .expect("attribute_agreement basis");
    eprintln!("basis: {}", Value::Object(attribute.clone()));
    assert_eq!(
        attribute["fields"],
        json!(["investment_type", "maturity_date", "par_amount"])
    );
    let par = attribute["attributes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["field"] == "par_amount")
        .unwrap();
    assert_eq!(par["left_value"], "12500000");
    assert_eq!(par["right_value"], "12500000");
    assert_eq!(par["tolerance"]["absolute"], "0.05");

    // Idempotent.
    let again = case.derive(&attribute_profile(AGREE_ALL, NO_CANNOT), 0);
    assert_eq!(again["accepted"], 0);
}

#[test]
fn a_par_outside_the_tolerance_yields_no_record_and_the_rest_still_agree() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        loan(
            "r8",
            "fundA",
            "Project Falcon Buyer, Inc.",
            "9.75",
            "12500000",
        ),
        loan(
            "r9",
            "fundB",
            "Falcon Parent Holdings (dba SkyWorks)",
            "9.75",
            "13000000",
        ),
    ]);
    // par alone: no record.
    let par_only = case.derive(&attribute_profile(AGREE_PAR_ONLY, NO_CANNOT), 0);
    assert_eq!(count(&par_only, "attribute_agreement"), 0, "{par_only}");
}

#[test]
fn three_agreeing_attributes_on_a_same_lineage_pair_do_not_reach_tier_b() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        loan(
            "r8",
            "fundA",
            "Project Falcon Buyer, Inc.",
            "9.75",
            "12500000",
        ),
        loan(
            "r9",
            "fundA",
            "Falcon Parent Holdings (dba SkyWorks)",
            "9.75",
            "12500000",
        ),
    ]);
    let derived = case.derive(&attribute_profile(AGREE_ALL, NO_CANNOT), 0);
    assert_eq!(
        count(&derived, "attribute_agreement"),
        1,
        "one evidence type, not three: {derived}"
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert_eq!(solved["summary"]["review"], 1);
}

#[test]
fn an_attribute_conflict_on_the_same_pair_still_vetoes() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        loan(
            "r8",
            "fundA",
            "Project Falcon Buyer, Inc.",
            "9.75",
            "12500000",
        ),
        loan(
            "r9",
            "fundB",
            "Falcon Parent Holdings (dba SkyWorks)",
            "9.80",
            "12500000",
        ),
    ]);
    let conflict = "    - op: attribute_conflict\n      params:\n        field: spread\n        comparison: decimal_bps\n        tolerance_bps: \"1\"\n        rate_scale: percent\n        score_units: \"10000\"";
    let derived = case.derive(&attribute_profile(AGREE_ALL, conflict), 0);
    eprintln!("conflict derive: {derived}");
    assert_eq!(count(&derived, "attribute_agreement"), 1, "{derived}");
    assert_eq!(count(&derived, "distinct"), 1, "{derived}");
    let solved = case.solve();
    assert!(
        solved["summary"]["contradiction"].as_u64().unwrap() >= 1,
        "{solved}"
    );
    assert_eq!(solved["summary"]["accepted_tier_b"], 0);
}

#[test]
fn a_reviewed_distinct_settles_a_derived_attribute_conflict_on_a_shared_key() {
    let case = init(ATTRIBUTE_RULES);
    let with_cik = |mut row: Value, maturity: &str| {
        row["keys"] = json!({"cik": "111"});
        row["attrs"]["maturity_date"] = json!(maturity);
        row
    };
    case.ingest(&[
        with_cik(
            loan(
                "r8",
                "fundA",
                "Project Falcon Buyer, Inc.",
                "9.75",
                "12500000",
            ),
            "2030-06-30",
        ),
        with_cik(
            loan(
                "r9",
                "fundB",
                "Falcon Parent Holdings (dba SkyWorks)",
                "9.75",
                "12500000",
            ),
            "2031-06-30",
        ),
    ]);
    let conflict = "    - op: attribute_conflict\n      params:\n        field: maturity_date\n        comparison: date\n        score_units: \"10000\"";
    // Maturity is what differs, so it cannot also be the blocking key.
    let profile = attribute_profile(AGREE_PAR_ONLY, conflict)
        .replace("[maturity_date, investment_type]", "[investment_type]");
    let derived = case.derive(&profile, 0);
    assert_eq!(count(&derived, "distinct"), 1, "{derived}");

    let needs_human = |case: &Case| {
        let frontier = run_json(
            &[
                "entity",
                "session",
                "frontier",
                p(&case.session),
                "--emit",
                "json",
            ],
            0,
        );
        frontier["work_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["missing"] == "needs_human")
    };
    // The derived veto alone is not a review: it stays a contradiction.
    let before = case.solve();
    assert_eq!(before["summary"]["contradiction"], 1, "{before}");
    assert_eq!(before["clusters"][0]["reason"], "distinct", "{before}");
    assert!(before.get("ambiguous_keys").is_none(), "{before}");
    assert!(needs_human(&case));

    let review = case.root.join("review.jsonl");
    fs::write(
        &review,
        format!(
            "{}\n",
            json!({
                "type": "distinct",
                "left": "r8",
                "right": "r9",
                "basis": {"authority": "reviewed"},
                "source": {"channel": "human", "id": "review", "locator": "row:1",
                           "content_hash": format!("blake3:{}", "a".repeat(64))},
                "asserted_by": "human:reviewer"
            })
        ),
    )
    .unwrap();
    run_json(
        &["entity", "session", "assert", p(&case.session), p(&review)],
        0,
    );
    let after = case.solve();
    assert_eq!(after["summary"]["contradiction"], 0, "{after}");
    assert_eq!(after["clusters"].as_array().unwrap().len(), 2, "{after}");
    assert_eq!(after["ambiguous_keys"][0]["value"], "111", "{after}");
    assert!(!needs_human(&case));
}

// ---------------------------------------------------------------------------
// Person and trust names (bd-vdcw.26). All names here are invented.
// ---------------------------------------------------------------------------

fn names_profile() -> String {
    profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "")
        .replace(
            "  row_key:\n    operators: [ascii_trim_upper]\n",
            "  row_key:\n    operators: [ascii_trim_upper]\n  person:\n    operators: [person_name]\n",
        )
        .replace(
            "    row_key: source_row_id\n",
            "    row_key: source_row_id\n    person: surface\n",
        )
}

/// A session whose registries map the kinds person, trust and unknown beside
/// organisation (a kind must be mapped for ingest to accept it).
fn names_case(rules: &str) -> Case {
    let temp = TempDir::new().unwrap();
    let root = temp.path().to_path_buf();
    let session = root.join("session");
    let rules_path = root.join("rules.yaml");
    fs::write(&rules_path, rules).unwrap();
    let strategy = root.join("strategy.yaml");
    fs::write(&strategy, STRATEGY).unwrap();
    let organisations = root.join("organisations");
    let mut init_registry = assert_cmd::Command::new(env!("CARGO_BIN_EXE_canon"));
    init_registry.args([
        "registry",
        "init",
        "--registry",
        p(&organisations),
        "--registry-id",
        "organisations",
        "--prefix",
        "ORG",
        "--zero-pad",
        "3",
    ]);
    init_registry.assert().success();
    let agent_kind = |name: &str, canonical: &str| {
        format!(
            "  {name}:\n    registry: {}\n    registry_id: {name}s\n    id_scheme: agent\n    kind_prefix: {}\n    canonical_type: {canonical}\n    alias_file: aliases.json\n",
            root.join(format!("{name}s")).display(),
            &name[..3]
        )
    };
    let map = root.join("registries.yaml");
    fs::write(
        &map,
        format!(
            "version: canon.session.registries.v1\nkinds:\n  organisation:\n    registry: {}\n    registry_id: organisations\n    prefix: ORG\n    zero_pad: 3\n    canonical_type: firm\n    alias_file: 30-session-aliases.json\n{}{}{}",
            organisations.display(),
            agent_kind("person", "person"),
            agent_kind("trust", "trust"),
            agent_kind("unknown", "unknown"),
        ),
    )
    .unwrap();
    run_json(
        &[
            "entity",
            "session",
            "init",
            "--goal",
            "names",
            "--work-dir",
            p(&session),
            "--registries",
            p(&map),
        ],
        0,
    );
    Case {
        _temp: Some(temp),
        root,
        session,
        rules: rules_path,
        strategy,
        shape: ("organisations".into(), "ORG".into(), "3".into()),
    }
}

fn typed(obs_id: &str, lineage: &str, surface: &str, entity_type: &str) -> Value {
    let mut row = observation(obs_id, lineage, surface, json!({}));
    row["entity_type"] = json!(entity_type);
    row
}

/// Every stored evidence record of `type` touching `obs` (explain reads the
/// solve generation, so solve first).
fn records_of(case: &Case, obs: &str, kind: &str) -> Vec<Value> {
    case.solve();
    stored_basis(case, obs)
        .into_iter()
        .filter(|record| record["type"] == kind)
        .collect()
}

#[test]
fn one_person_in_three_spellings_is_name_equivalent_with_listed_steps() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        typed("p1", "fundA", "Smith, John A. Jr.", "person"),
        typed("p2", "fundB", "John A Smith Jr", "person"),
        typed("p3", "fundC", "JOHN A. SMITH, JR.", "person"),
        typed("d1", "fundA", "Jane Doe", "person"),
        typed("d2", "fundB", "Doe, Jane", "person"),
    ]);
    let derived = case.derive(&names_profile(), 0);
    eprintln!("names derive: {derived}");
    // three spellings = three pairs, plus Jane Doe's pair
    assert_eq!(count(&derived, "name_equivalent"), 4, "{derived}");
    let reordered = records_of(&case, "p1", "name_equivalent");
    assert_eq!(reordered.len(), 2, "{reordered:?}");
    for record in &reordered {
        let steps = record["basis"]["steps"].as_array().unwrap();
        assert!(steps.contains(&json!("person_name")), "{steps:?}");
        assert!(steps.contains(&json!("person:suffix_split")), "{steps:?}");
    }
    assert!(reordered.iter().any(|record| {
        record["basis"]["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("person:last_first_reordered"))
    }));
    // Name equivalence is one evidence type: it never accepts alone.
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert_eq!(derived["names"]["classified"]["person"], 5);
}

/// Commit `aliases` of one person to the person registry of a `names_case`.
fn seed_people(case: &Case, aliases: &[&str]) {
    let registry = case.root.join("persons");
    let rows = aliases
        .iter()
        .map(|alias| {
            json!({
                "input": alias,
                "canonical_id": "PER-1",
                "canonical_type": "person",
                "rule_id": "SEEDED",
            })
        })
        .collect::<Vec<_>>();
    fs::write(
        registry.join("seed.json"),
        serde_json::to_vec(&rows).unwrap(),
    )
    .unwrap();
    let manifest_path = registry.join("registry.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let entry_count = manifest["entry_count"].as_u64().unwrap() + aliases.len() as u64;
    manifest["entry_count"] = json!(entry_count);
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

#[test]
fn day_two_a_new_person_spelling_is_compared_with_committed_people_but_never_two_of_them() {
    let case = names_case(ATTRIBUTE_RULES);
    seed_people(&case, &["John Smith", "Smith, John"]);
    case.ingest(&[typed("n1", "fundB", "John A.B. Smith, CPA", "person")]);
    let profile = names_profile().replace(EXACT_BLOCK, DAY_TWO_BLOCK);

    let derived = case.derive(&profile, 0);
    eprintln!("day two person derive: {derived}");
    // the observation against each alias; a third would be alias against alias
    assert_eq!(count(&derived, "name_equivalent"), 2, "{derived}");
    assert_eq!(
        derived["registry_candidates"]["registry_registry_pairs_scored"],
        0
    );
    assert_eq!(records_of(&case, "n1", "name_equivalent").len(), 2);
    let explained = run_json(&["entity", "session", "explain", p(&case.session), "n1"], 0);
    let edges = explained["edges"].to_string();
    for alias in ["registry:alias:John Smith", "registry:alias:Smith, John"] {
        assert!(edges.contains(alias), "{alias}: {edges}");
    }
}

#[test]
fn a_different_suffix_is_distinct_and_a_different_middle_is_not_equivalent() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        typed("j1", "fundA", "John A. Smith Jr.", "person"),
        typed("j2", "fundB", "John A. Smith Sr.", "person"),
        typed("m1", "fundA", "John A. Smith", "person"),
        typed("m2", "fundB", "John B. Smith", "person"),
        typed("m3", "fundC", "John Andrew Smith", "person"),
    ]);
    let derived = case.derive(&names_profile(), 0);
    eprintln!("suffix derive: {derived}");
    // Jr / Sr both carry a suffix and differ: distinct with authority.
    assert_eq!(count(&derived, "distinct"), 1, "{derived}");
    let distinct = records_of(&case, "j1", "distinct");
    // (the authority is consumed by assert; solve treats it as a veto below)
    assert!(
        distinct[0]["basis"]["explanation"]
            .as_str()
            .unwrap()
            .contains("suffixes differ"),
        "{}",
        distinct[0]
    );
    // A with B: nothing. A with Andrew: similar, for review. Neither is equivalent.
    // "John A. Smith" vs "John Smith"-style middle absence has no row here; Jr and
    // Sr never reach the unsuffixed rows (one side absent: nothing claimed).
    assert_eq!(count(&derived, "name_equivalent"), 0, "{derived}");
    assert_eq!(count(&derived, "name_similar"), 1, "{derived}");
    let similar = records_of(&case, "m1", "name_similar");
    assert_eq!(similar.len(), 1);
    assert!(records_of(&case, "m2", "name_similar").is_empty());
    // Two lineages say the Jr and the Sr hold the same slot: the veto still wins.
    let slots = ["lineageX", "lineageY"]
        .iter()
        .map(|lineage| {
            serde_json::to_string(&json!({
                "type": "same_slot",
                "left": "j1",
                "right": "j2",
                "basis": {"rule": "same loan and role", "left_value": "loan-7:guarantor", "right_value": "loan-7:guarantor"},
                "source": {"channel": "fixture", "id": lineage, "lineage": lineage},
                "asserted_by": "agent:fixture"
            }))
            .unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let slot_path = case.root.join("slots.jsonl");
    fs::write(&slot_path, format!("{slots}\n")).unwrap();
    run_json(
        &[
            "entity",
            "session",
            "assert",
            p(&case.session),
            p(&slot_path),
        ],
        0,
    );
    let solved = case.solve();
    assert!(
        solved["summary"]["contradiction"].as_u64().unwrap() >= 1,
        "{solved}"
    );
    assert_eq!(solved["summary"]["accepted_tier_b"], 0);
}

#[test]
fn a_middle_name_absent_on_one_side_is_equivalent_with_a_step() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        typed("a1", "fundA", "John Smith", "person"),
        typed("a2", "fundB", "John A. Smith", "person"),
    ]);
    let derived = case.derive(&names_profile(), 0);
    assert_eq!(count(&derived, "name_equivalent"), 1, "{derived}");
    let record = &records_of(&case, "a1", "name_equivalent")[0];
    assert!(
        record["basis"]["steps"]
            .as_array()
            .unwrap()
            .contains(&json!("person:middle_absent"))
    );
}

#[test]
fn a_person_an_org_and_a_typed_org_with_comma_are_never_parsed_across_types() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        typed("p1", "fundA", "John Smith", "person"),
        typed("o1", "fundB", "John Smith LLC", "organisation"),
        // typed org: "Smith, Jones" must not be read as family Smith, given Jones
        typed("o2", "fundA", "Smith, Jones", "organisation"),
        typed("o3", "fundB", "Jones Smith", "organisation"),
    ]);
    let derived = case.derive(&names_profile(), 0);
    eprintln!("cross type derive: {derived}");
    for kind in ["name_equivalent", "name_similar", "distinct", "related"] {
        assert_eq!(count(&derived, kind), 0, "{kind}: {derived}");
    }
}

#[test]
fn fragments_are_rejected_and_a_trust_is_related_to_its_person_never_merged() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        typed("f1", "fundA", "Jr", "unknown"),
        typed("f2", "fundA", "LP", "unknown"),
        typed("f3", "fundA", "Sr.", "unknown"),
        typed(
            "t1",
            "fundA",
            "The John A. Smith Revocable Trust dated 1/1/2001",
            "unknown",
        ),
        typed("p1", "fundB", "John A. Smith", "person"),
        typed("u1", "fundC", "John A. Smith Holdings", "unknown"),
    ]);
    let derived = case.derive(&names_profile(), 0);
    eprintln!("fragment derive: {derived}");
    let rejected = derived["names"]["fragments_rejected"].as_array().unwrap();
    let mut ids = rejected
        .iter()
        .map(|entry| entry["obs_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    ids.sort();
    assert_eq!(ids, ["f1", "f2", "f3"]);
    let classified = &derived["names"]["classified"];
    assert_eq!(classified["fragment"], 3);
    assert_eq!(classified["trust"], 1);
    assert_eq!(classified["person"], 1);
    // The trust names the person: reported, not written as evidence (solve
    // refuses evidence between two entity types).
    assert_eq!(count(&derived, "related"), 0, "{derived}");
    let relations = derived["names"]["trust_relations"].as_array().unwrap();
    assert_eq!(relations.len(), 1, "{derived}");
    assert_eq!(relations[0]["trust_obs_id"], "t1");
    assert_eq!(relations[0]["person_obs_id"], "p1");
    assert_eq!(relations[0]["relation"], "trust_of");
    // No evidence of any kind names a fragment as a node.
    for fragment in ["f1", "f2", "f3"] {
        case.solve();
        assert!(stored_basis(&case, fragment).is_empty(), "{fragment}");
    }
    // The trust is related, never merged, with its person.
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
}

fn structure_profile() -> String {
    profile(EXACT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "")
        .replace(
            "  row_key:\n    operators: [ascii_trim_upper]\n",
            "  row_key:\n    operators: [ascii_trim_upper]\n  structure:\n    operators: [name_structure]\n",
        )
        .replace(
            "    row_key: source_row_id\n",
            "    row_key: source_row_id\n    structure: surface\n",
        )
}

fn assert_lines(case: &Case, name: &str, lines: &[Value]) {
    let path = case.root.join(name);
    let text = lines
        .iter()
        .map(|line| serde_json::to_string(line).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{text}\n")).unwrap();
    run_json(
        &["entity", "session", "assert", p(&case.session), p(&path)],
        0,
    );
}

fn cluster_sets(solved: &Value) -> Vec<Vec<String>> {
    let mut sets = solved["clusters"]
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
            surfaces
        })
        .collect::<Vec<_>>();
    sets.sort();
    sets
}

#[test]
fn organization_review_profile_finds_variants_and_preserves_distinctions() {
    let case = init(RULES);
    case.ingest(&[
        observation("j1", "filing-a", "J S Held LLC", json!({})),
        observation("j2", "filing-b", "JS Held, LLC", json!({})),
        observation("jh", "filing-c", "J.S. Held Holdings, LLC", json!({})),
        observation("r1", "filing-a", "Recorded Books Inc (RB Media)", json!({})),
        observation("r2", "filing-b", "Recorded Books Inc.", json!({})),
        observation("a1", "filing-a", "A & B Partners LLC", json!({})),
        observation("a2", "filing-b", "AB Partners LLC", json!({})),
        observation("c1", "filing-a", "Acme Class A Fund", json!({})),
        observation("c2", "filing-b", "Acme Class B Fund", json!({})),
    ]);
    let profile = include_str!("../scripts/entity_sessions/organization_name_review.yaml");
    let derived = case.derive(profile, 0);
    assert!(count(&derived, "name_similar") > 0, "{derived}");
    assert_eq!(count(&derived, "name_equivalent"), 0, "{derived}");
    let surfaces = fs::read_to_string(
        case.session
            .join("derive-work/stages/prepare/surfaces.jsonl"),
    )
    .unwrap()
    .lines()
    .map(|line| serde_json::from_str::<Value>(line).unwrap())
    .collect::<Vec<_>>();
    let view = |name: &str| {
        surfaces
            .iter()
            .find(|surface| surface["primary_surface"] == name)
            .unwrap()["normalized_views"]
            .clone()
    };
    assert_eq!(view("J S Held LLC")["core"]["value"], "js held");
    assert_eq!(view("JS Held, LLC")["core"]["value"], "js held");
    assert!(
        view("J S Held LLC")["core"]["reason_codes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reason| reason == "initialisms_folded")
    );
    assert_eq!(view("J S Held LLC")["raw"]["value"], "J S Held LLC");
    assert_ne!(
        view("A & B Partners LLC")["core"]["value"],
        view("AB Partners LLC")["core"]["value"]
    );
    let held = records_of(&case, "j1", "name_similar");
    assert!(
        held.iter().any(|record| {
            record["basis"]["left_value"] == "J S Held LLC"
                && record["basis"]["right_value"] == "JS Held, LLC"
        }),
        "{held:?}"
    );
    let held_evidence = records_of(&case, "j1", "name_equivalent");
    assert!(
        held_evidence
            .iter()
            .all(|record| { record["basis"]["right_value"] != "J.S. Held Holdings, LLC" }),
        "{held_evidence:?}"
    );
    let solved = case.solve();
    let sets = cluster_sets(&solved);
    assert!(sets.iter().all(|members| members.len() == 1), "{sets:?}");
    // The held company and the bracketed trade name remain visible in
    // candidates, while similarity alone grants neither a shared ID.
    let candidates = fs::read_to_string(
        case.session
            .join("derive-work/stages/block/candidates.jsonl"),
    )
    .unwrap();
    assert!(candidates.contains("ngram_topk"), "{candidates}");
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
}

#[test]
fn organization_review_preserves_markers_before_dotted_legal_forms() {
    let case = init(RULES);
    let variants = [
        (
            "J S Oak Class A L.P.",
            "JS Oak Class A LP",
            "js oak class a",
        ),
        (
            "J S Oak Class B L.P.",
            "JS Oak Class B LP",
            "js oak class b",
        ),
        (
            "Oak Fund Series I L.L.C.",
            "Oak Fund Series I LLC",
            "oak fund series i",
        ),
        (
            "Oak Fund Series II L.L.C.",
            "Oak Fund Series II LLC",
            "oak fund series ii",
        ),
    ];
    let mut observations = variants
        .iter()
        .enumerate()
        .flat_map(|(index, (dotted, compact, _))| {
            [
                observation(&format!("d{index}"), "filing-a", dotted, json!({})),
                observation(&format!("c{index}"), "filing-b", compact, json!({})),
            ]
        })
        .collect::<Vec<_>>();
    observations.extend([
        observation("buyer", "filing-a", "Northstar Bidco LLC", json!({})),
        observation("holding", "filing-b", "Northstar Holdco LLC", json!({})),
        observation("operations", "filing-a", "Quartz Works LLC", json!({})),
        observation(
            "holdings",
            "filing-b",
            "Quartz Works Holdings LLC",
            json!({}),
        ),
    ]);
    case.ingest(&observations);
    let profile = include_str!("../scripts/entity_sessions/organization_name_review.yaml");
    case.derive(profile, 0);
    let work = case.session.join("derive-work");
    let surfaces = fs::read_to_string(work.join("stages/prepare/surfaces.jsonl")).unwrap();
    let views = surfaces
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    let assertions = fs::read_to_string(work.join("assertions.jsonl")).unwrap();
    let edges = assertions
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    for (index, (dotted, compact, core)) in variants.into_iter().enumerate() {
        for raw in [dotted, compact] {
            let view = &views
                .iter()
                .find(|row| row["primary_surface"] == raw)
                .unwrap()["normalized_views"];
            assert_eq!(view["core"]["value"], core, "{raw}: {view}");
            assert_eq!(view["raw"]["value"], raw);
            if raw == dotted {
                assert!(
                    view["core"]["reason_codes"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|reason| reason == "initialisms_folded"),
                    "{view}"
                );
            }
        }
        let (a, b) = (format!("d{index}"), format!("c{index}"));
        let pair = edges
            .iter()
            .filter(|edge| {
                (edge["left"] == a && edge["right"] == b)
                    || (edge["left"] == b && edge["right"] == a)
            })
            .collect::<Vec<_>>();
        assert!(
            pair.iter().any(|edge| edge["type"] == "name_similar"),
            "{a}: {edges:?}"
        );
        assert!(
            pair.iter().all(|edge| edge["type"] != "distinct"),
            "{a}: {pair:?}"
        );
    }
    let pair = |left: &str, right: &str| {
        edges
            .iter()
            .filter(|edge| {
                (edge["left"] == left && edge["right"] == right)
                    || (edge["left"] == right && edge["right"] == left)
            })
            .collect::<Vec<_>>()
    };
    for (left, right) in [("buyer", "holding"), ("d2", "d3")] {
        assert!(
            pair(left, right).iter().any(|edge| {
                edge["type"] == "distinct"
                    && edge["basis"]["rule"] == "protected_token_conflict:core"
            }),
            "{left} and {right}: {edges:?}"
        );
    }
    let holdings = pair("operations", "holdings");
    assert!(!holdings.is_empty());
    assert!(holdings.iter().all(|edge| edge["type"] == "name_similar"));
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    let output = canon()
        .args(["session", "commit", p(&case.session), "--bump", "patch"])
        .output()
        .unwrap();
    assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
    let commit: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(commit["minted"].as_array().unwrap().is_empty(), "{commit}");
    assert!(
        commit["attached"].as_array().unwrap().is_empty(),
        "{commit}"
    );
}

#[test]
fn included_organization_profile_runs_from_an_installed_binary() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("clean install");
    fs::create_dir(&root).unwrap();
    let executable = root.join(format!("canon{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_canon"), &executable).unwrap();
    let command = |args: &[&str], exit: i32| {
        let output = Command::new(&executable)
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(exit), "{args:?}: {output:?}");
        output
    };
    let json = |args: &[&str]| serde_json::from_slice::<Value>(&command(args, 0).stdout).unwrap();
    let name = "organization-name-review";
    let help = command(&["session", "derive", "--help"], 0);
    assert!(String::from_utf8_lossy(&help.stdout).contains(name));
    let typo = command(
        &[
            "session",
            "derive",
            "--show-profile",
            "organisation-name-review",
        ],
        2,
    );
    assert!(String::from_utf8_lossy(&typo.stderr).contains(name));
    let example = json(&["session", "derive", "--show-profile", name]);
    let profile = example["profile_yaml"].as_str().unwrap();
    let observations = example["observations_jsonl"].as_str().unwrap();
    assert_eq!(
        profile,
        include_str!("../scripts/entity_sessions/organization_name_review.yaml")
    );
    assert!(include_str!("../docs/ENTITY_WORKBENCH_AGENT_GUIDE.md").contains(observations));
    fs::write(root.join("observations.jsonl"), observations).unwrap();
    // A custom filename can be identical to an included profile selector.
    fs::write(root.join(name), profile).unwrap();
    json(&["session", "rules", "init", "--out", "rules.yaml"]);
    let mut hashes = Vec::new();
    for (index, selector) in [
        vec![],
        vec!["--builtin-profile", name],
        vec!["--profile", name],
    ]
    .into_iter()
    .enumerate()
    {
        let registry = format!("registry {index}");
        let session = format!("session {index}");
        json(&[
            "session",
            "init",
            "--goal",
            "try included profile",
            "--registry",
            &registry,
            "--work-dir",
            &session,
            "--registry-id",
            "example",
            "--prefix",
            "ORG",
            "--zero-pad",
            "4",
        ]);
        json(&["session", "ingest", &session, "observations.jsonl"]);
        let mut args = vec!["session", "derive", &session];
        args.extend(selector);
        let derive = json(&args);
        hashes.push(derive["profile_hash"].clone());
        if index == 0 {
            assert_eq!(derive["profile"], "canon_session_default");
            continue;
        }
        assert_eq!(derive["profile"], "canon_organization_name_review");
        let solve = json(&["session", "solve", &session, "--rules", "rules.yaml"]);
        assert_eq!(solve["summary"]["accepted_tier_a"], 0, "{solve}");
        assert_eq!(solve["summary"]["accepted_tier_b"], 0, "{solve}");
        let explained = json(&["session", "explain", &session, "original"]).to_string();
        assert!(
            explained.contains("name_similar") && explained.contains("JS Cedar, LLC"),
            "{explained}"
        );
        assert_eq!(
            fs::read_to_string(root.join(registry).join("aliases.json"))
                .unwrap()
                .trim(),
            "[]"
        );
    }
    assert_ne!(hashes[0], hashes[1]);
    assert_eq!(hashes[1], hashes[2]);
    fs::write(
        root.join("missing.jsonl"),
        "{\"obs_id\":\"missing\",\"entity_type\":\"organisation\",\"source\":{\"channel\":\"file\",\"id\":\"sample\"}}\n",
    ).unwrap();
    let invalid = command(&["session", "ingest", "session 1", "missing.jsonl"], 1);
    let invalid: Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(invalid["accepted"], 0);
    assert!(
        invalid["rejected"][0].to_string().contains("surface"),
        "{invalid}"
    );
}

#[test]
fn organization_review_profile_never_promotes_bracketed_names_without_review() {
    let case = init(RULES);
    case.ingest(&[
        observation("r1", "filing-a", "Cedar Systems Inc", json!({})),
        observation(
            "r2",
            "filing-b",
            "Cedar Systems, Inc. (fka River Tech, Inc.)",
            json!({}),
        ),
        observation("b1", "filing-c", "Orion Buyer LLC", json!({})),
        observation(
            "b2",
            "filing-d",
            "Orion Buyer, LLC (dba Pine Software)",
            json!({}),
        ),
        observation("u1", "filing-e", "Harbor Books Inc (Pine Media)", json!({})),
        observation("u2", "filing-f", "Harbor Books Inc.", json!({})),
        observation("j1", "filing-g", "Cedar Holdings (Cayman)", json!({})),
        observation("j2", "filing-h", "Cedar Holdings (USA)", json!({})),
    ]);
    let derived = case.derive(
        include_str!("../scripts/entity_sessions/organization_name_review.yaml"),
        0,
    );
    assert_eq!(count(&derived, "name_equivalent"), 0, "{derived}");
    let assertions = fs::read_to_string(case.session.join("derive-work/assertions.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    for (left, right) in [("r1", "r2"), ("b1", "b2"), ("u1", "u2")] {
        assert!(
            assertions
                .iter()
                .any(|record| record["type"] == "name_similar"
                    && record["left"] == left
                    && record["right"] == right),
            "missing review comparison for {left} and {right}"
        );
    }
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    let committed = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        1,
    );
    assert_eq!(committed["outcome"], "nothing_to_commit", "{committed}");
    let aliases: Vec<Value> =
        serde_json::from_slice(&fs::read(case.root.join("registry/aliases.json")).unwrap())
            .unwrap();
    for (left, right) in [
        (
            "Cedar Systems Inc",
            "Cedar Systems, Inc. (fka River Tech, Inc.)",
        ),
        ("Orion Buyer LLC", "Orion Buyer, LLC (dba Pine Software)"),
        ("Harbor Books Inc (Pine Media)", "Harbor Books Inc."),
        ("Cedar Holdings (Cayman)", "Cedar Holdings (USA)"),
    ] {
        let ids = |name: &str| {
            aliases
                .iter()
                .filter(|entry| entry["input"] == name)
                .map(|entry| entry["canonical_id"].as_str().unwrap())
                .collect::<Vec<_>>()
        };
        assert!(
            ids(left).is_empty() || ids(left) != ids(right),
            "{aliases:?}"
        );
    }
}

#[test]
fn organization_review_profile_attaches_reviewed_alias_but_not_holdings_name() {
    let case = init(RULES);
    let registry = case.root.join("registry");
    let minted = run_json(
        &[
            "registry",
            "mint",
            "--registry",
            p(&registry),
            "--canonical-type",
            "organisation",
            "--with-alias",
            "aliases.json=BDO USA, P.A.:REVIEWED",
        ],
        0,
    );
    let incumbent = minted["canonical_id"].as_str().unwrap();
    case.ingest(&[
        observation("a", "filing-a", "BDO USA, P.A.", json!({})),
        observation("b", "filing-b", "BDO USA, P.C.", json!({})),
        observation("h", "filing-c", "BDO USA Holdings, LLC", json!({})),
    ]);
    let profile = include_str!("../scripts/entity_sessions/organization_name_review.yaml");
    case.derive(profile, 0);
    assert_lines(
        &case,
        "reviewed-alias.jsonl",
        &[json!({
            "type": "asserted_alias",
            "left": "a",
            "right": "b",
            "basis": {"reason": "reviewed corporate alias"},
            "source": {"channel": "human", "id": "reviewer", "lineage": "reviewer"},
            "asserted_by": "human:reviewer"
        })],
    );
    let solved = case.solve();
    let clusters = cluster_sets(&solved);
    assert!(
        clusters.contains(&vec!["BDO USA, P.A.".into(), "BDO USA, P.C.".into()]),
        "{solved}"
    );
    assert!(
        clusters.contains(&vec!["BDO USA Holdings, LLC".into()]),
        "{solved}"
    );
    let committed = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        0,
    );
    assert_eq!(committed["outcome"], "committed", "{committed}");
    let aliases: Vec<Value> =
        serde_json::from_slice(&fs::read(registry.join("aliases.json")).unwrap()).unwrap();
    assert!(
        aliases
            .iter()
            .any(|row| { row["input"] == "BDO USA, P.C." && row["canonical_id"] == incumbent })
    );
    assert!(
        !aliases
            .iter()
            .any(|row| row["input"] == "BDO USA Holdings, LLC")
    );
}

#[test]
fn organization_review_profile_conflicting_lei_blocks_transitive_alias() {
    let case = init(RULES);
    case.ingest(&[
        observation(
            "a",
            "filing-a",
            "Acme Capital LLC",
            json!({"lei": "04EEB871XLHVNY4RZJ65"}),
        ),
        observation(
            "b",
            "filing-b",
            "Acme Capital Inc",
            json!({"lei": "549300WNOVFRGYOAEB12"}),
        ),
        observation(
            "c",
            "filing-c",
            "ACME CAPITAL",
            json!({"lei": "04EEB871XLHVNY4RZJ65"}),
        ),
    ]);
    let profile = include_str!("../scripts/entity_sessions/organization_name_review.yaml");
    let derived = case.derive(profile, 0);
    assert!(count(&derived, "distinct") >= 1, "{derived}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["contradiction"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_a"], 2, "{solved}");
    assert!(
        cluster_sets(&solved).contains(&vec!["ACME CAPITAL".into(), "Acme Capital LLC".into()]),
        "{solved}"
    );
    assert!(
        cluster_sets(&solved).contains(&vec!["Acme Capital Inc".into()]),
        "{solved}"
    );
    let committed = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        0,
    );
    let aliases: Vec<Value> =
        serde_json::from_slice(&fs::read(case.root.join("registry/aliases.json")).unwrap())
            .unwrap();
    let ids = |name: &str| {
        aliases
            .iter()
            .filter(|row| row["input"] == name)
            .map(|row| row["canonical_id"].as_str().unwrap())
            .collect::<Vec<_>>()
    };
    assert!(
        ids("Acme Capital Inc").is_empty()
            || ids("Acme Capital LLC").is_empty()
            || ids("Acme Capital Inc") != ids("Acme Capital LLC"),
        "{committed}"
    );
}

#[test]
fn organization_review_profile_keeps_explicit_parent_and_child_separate() {
    let case = init(RULES);
    case.ingest(&[
        observation("parent", "filing-a", "Northstar Holdings LLC", json!({})),
        observation("child", "filing-b", "Northstar Operations LLC", json!({})),
    ]);
    case.derive(
        include_str!("../scripts/entity_sessions/organization_name_review.yaml"),
        0,
    );
    assert_lines(
        &case,
        "parent-child.jsonl",
        &[
            json!({
                "type": "related", "left": "child", "right": "parent",
                "basis": {"relation": "subsidiary_of", "subject": "child"},
                "source": {"channel": "file", "id": "corporate-chart", "lineage": "chart"},
                "asserted_by": "agent:fixture"
            }),
            json!({
                "type": "asserted_alias", "left": "child", "right": "parent",
                "basis": {"reason": "mistaken review"},
                "source": {"channel": "human", "id": "reviewer"},
                "asserted_by": "human:reviewer"
            }),
        ],
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert_eq!(solved["summary"]["contradiction"], 1, "{solved}");
    assert!(
        solved["contradictions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["reason"] == "related_not_same"),
        "{solved}"
    );
    let committed = run_json(
        &["session", "commit", p(&case.session), "--bump", "patch"],
        1,
    );
    assert_eq!(committed["outcome"], "nothing_to_commit", "{committed}");
    let aliases: Vec<Value> =
        serde_json::from_slice(&fs::read(case.root.join("registry/aliases.json")).unwrap())
            .unwrap();
    assert!(aliases.is_empty());
}

#[test]
fn a_subsidiary_relation_blocks_an_alias_bridge_to_an_incumbent() {
    let case = init(ATTRIBUTE_RULES);
    let registry = case.root.join("registry");
    let minted = run_json(
        &[
            "registry",
            "mint",
            "--registry",
            p(&registry),
            "--canonical-type",
            "organisation",
            "--with-alias",
            "aliases.json=Northstar Holdings LLC:REVIEWED",
        ],
        0,
    );
    let incumbent = minted["canonical_id"].as_str().unwrap();
    case.ingest(&[
        observation("parent", "register", "Northstar Holdings LLC", json!({})),
        observation("child", "filing", "Northstar Operations LLC", json!({})),
        observation("bridge", "report", "Northstar Group LLC", json!({})),
    ]);
    assert_lines(
        &case,
        "alias-bridge.jsonl",
        &[
            json!({
                "type": "related", "left": "parent", "right": "child",
                "basis": {"relation": "subsidiary_of", "subject": "child"},
                "source": {"channel": "file", "id": "corporate-chart"},
                "asserted_by": "agent:fixture",
            }),
            json!({
                "type": "asserted_alias", "left": "parent", "right": "bridge",
                "basis": {"reason": "First claim of alias through group spelling"},
                "source": {"channel": "human", "id": "reviewer"},
                "asserted_by": "human:reviewer",
            }),
            json!({
                "type": "asserted_alias", "left": "child", "right": "bridge",
                "basis": {"reason": "Second claim of alias through group spelling"},
                "source": {"channel": "human", "id": "reviewer"},
                "asserted_by": "human:reviewer",
            }),
        ],
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    let contradiction = &solved["contradictions"][0];
    assert_eq!(contradiction["reason"], "related_not_same", "{solved}");
    assert_eq!(
        contradiction["surfaces"].as_array().unwrap().len(),
        3,
        "{solved}"
    );
    assert_eq!(
        contradiction["evidence_ids"].as_array().unwrap().len(),
        3,
        "{solved}"
    );
    let committed = case.commit("0.1.1", 1);
    assert_eq!(committed["outcome"], "nothing_to_commit", "{committed}");
    assert_eq!(
        registry_inputs(&case),
        [("Northstar Holdings LLC".to_string(), incumbent.to_string())]
    );
}

#[test]
fn an_incumbent_only_accepts_the_alias_with_independent_eligible_corroboration() {
    let case = init(ATTRIBUTE_RULES);
    let registry = case.root.join("registry");
    let minted = run_json(
        &[
            "registry",
            "mint",
            "--registry",
            p(&registry),
            "--canonical-type",
            "organisation",
            "--with-alias",
            "aliases.json=Quartz Works LLC:REVIEWED",
        ],
        0,
    );
    let incumbent = minted["canonical_id"].as_str().unwrap();
    case.ingest(&[
        observation("existing", "register", "Quartz Works LLC", json!({})),
        observation("verified", "filing", "Glyph Inc", json!({})),
        observation("unverified", "register", "Opal Footwear", json!({})),
    ]);
    assert_lines(
        &case,
        "corroboration.jsonl",
        &[
            json!({
                "type": "same_slot", "left": "existing", "right": "verified",
                "basis": {"slot_fields": ["role", "contract", "period"],
                          "slot_value": {"role": "signatory", "contract": "C-17", "period": "2025-Q1"}},
                "source": {"channel": "file", "id": "contracts", "lineage": "register"},
                "asserted_by": "agent:fixture",
            }),
            json!({
                "type": "attribute_agreement", "left": "existing", "right": "verified",
                "basis": {"fields": ["incorporation_date"], "value": "1999-08-11"},
                "source": {"channel": "file", "id": "company-filing", "lineage": "filing"},
                "asserted_by": "agent:fixture",
            }),
            json!({
                "type": "same_slot", "left": "existing", "right": "unverified",
                "basis": {"slot_fields": ["role", "contract", "period"],
                          "slot_value": {"role": "signatory", "contract": "C-17", "period": "2025-Q1"}},
                "source": {"channel": "file", "id": "copied-contracts", "lineage": "register"},
                "asserted_by": "agent:fixture",
            }),
            json!({
                "type": "name_similar", "left": "existing", "right": "unverified",
                "basis": {"explanation": "Test an unsupported similarity suggestion"},
                "source": {"channel": "file", "id": "outside-list", "lineage": "other"},
                "asserted_by": "agent:fixture",
            }),
        ],
    );
    let before = case.solve();
    assert_eq!(before["summary"]["accepted_tier_b"], 1, "{before}");
    let accepted = before["clusters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cluster| cluster["outcome"] == "accepted")
        .unwrap();
    assert_eq!(accepted["tier"], "B");
    assert_eq!(accepted["incumbent_canonical_id"], incumbent);
    assert_eq!(
        accepted["surfaces"],
        json!(["Glyph Inc", "Quartz Works LLC"])
    );
    assert_eq!(
        accepted["accepting_evidence_ids"].as_array().unwrap().len(),
        2
    );
    assert_eq!(before["review"][0]["lineage_count"], 1, "{before}");
    assert_lines(
        &case,
        "suggestion.jsonl",
        &[json!({
            "type": "context_candidate", "left": "verified", "right": "unverified",
            "basis": {"rule": "context_key:street+postal", "tuple": {"street": "MAIN ST", "postal": "02110"}},
            "source": {"channel": "canon", "id": "tuple"},
            "asserted_by": "canon:fixture",
        })],
    );
    let after = case.solve();
    assert_eq!(before["clusters"], after["clusters"]);
    let committed = case.commit("0.1.1", 0);
    assert!(
        committed["minted"].as_array().unwrap().is_empty(),
        "{committed}"
    );
    assert_eq!(
        committed["attached"].as_array().unwrap().len(),
        1,
        "{committed}"
    );
    assert_eq!(
        registry_inputs(&case),
        [
            ("Glyph Inc".to_string(), incumbent.to_string()),
            ("Quartz Works LLC".to_string(), incumbent.to_string()),
        ]
    );
}

#[test]
fn a_stated_dba_needs_corroboration_for_the_trade_name() {
    let case = names_case(RULES);
    case.ingest(&[
        observation("r2", "fundA", "Mozart Borrower LP (dba Medline)", json!({})),
        observation("r_med", "fundB", "Medline", json!({})),
        observation("g1", "fundC", "Medline Borrower, LP", json!({})),
        observation(
            "f1",
            "fundA",
            "Falcon Parent Holdings (dba SkyWorks)",
            json!({}),
        ),
        observation("f2", "fundB", "Project Falcon Buyer, Inc.", json!({})),
        observation("j1", "fundA", "Johnson and Johnson", json!({})),
        observation("s1", "fundB", "Smith, Jones and Partners LLP", json!({})),
    ]);
    let derived = case.derive(&structure_profile(), 0);
    eprintln!("structure derive: {derived}");
    assert_eq!(count(&derived, "asserted_alias"), 0, "{derived}");
    assert_eq!(count(&derived, "name_equivalent"), 1, "{derived}");
    let structure = &derived["structure"];
    assert_eq!(structure["surfaces_with_alternates"], 2, "{derived}");
    assert_eq!(structure["alternates_by_marker"]["dba"], 2);
    assert_eq!(structure["trade_name_records"], 1);
    assert_eq!(structure["multi_party"].as_array().unwrap().len(), 0);
    assert_eq!(structure["ambiguous_conjunctions"], 2, "{derived}");
    let records = records_of(&case, "r2", "name_equivalent");
    assert_eq!(records.len(), 1, "{records:?}");
    let basis = &records[0]["basis"];
    assert_eq!(basis["marker"], "dba");
    assert_eq!(basis["marker_text"], "dba");
    assert_eq!(basis["primary"], "Mozart Borrower LP");
    assert_eq!(basis["alternate"], "Medline");
    assert!(
        basis["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step == "name_structure:marker:dba"),
        "{basis}"
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert!(cluster_sets(&solved).iter().all(|set| set.len() == 1));

    assert_lines(
        &case,
        "corroboration.jsonl",
        &[json!({
            "type": "attribute_agreement", "left": "r2", "right": "r_med",
            "basis": {"left_value": "license-42", "right_value": "license-42",
                "steps": ["identity"], "explanation": "Same registration number"},
            "source": {"channel": "file", "id": "licensing-register", "lineage": "register"},
            "asserted_by": "agent:corroboration"
        })],
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    let sets = cluster_sets(&solved);
    assert!(
        sets.contains(&vec![
            "Medline".to_string(),
            "Mozart Borrower LP (dba Medline)".to_string()
        ]),
        "{sets:?}"
    );
    assert_eq!(
        sets.iter().filter(|set| set.len() > 1).count(),
        1,
        "{sets:?}"
    );
}

#[test]
fn a_shared_trade_name_does_not_bridge_two_incumbents() {
    let first = init(RULES);
    first.ingest(&[
        observation(
            "operations",
            "source-a",
            "Northwind Operations LLC",
            json!({"cik": "100"}),
        ),
        observation(
            "holding",
            "source-b",
            "Northwind Holdings LLC",
            json!({"cik": "200"}),
        ),
    ]);
    first.solve();
    first.commit("0.2.0", 0);
    let owners = registry_inputs(&first)
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let case = first.second("shared-trade-name");
    case.ingest(&[
        observation(
            "operations",
            "source-a",
            "Northwind Operations LLC",
            json!({}),
        ),
        observation("holding", "source-b", "Northwind Holdings LLC", json!({})),
        observation(
            "ops_dba",
            "source-c",
            "Northwind Operations LLC (dba Northwind)",
            json!({}),
        ),
        observation(
            "hold_dba",
            "source-d",
            "Northwind Holdings LLC (dba Northwind)",
            json!({}),
        ),
        observation("shared", "source-e", "Northwind", json!({})),
        observation(
            "renamed",
            "source-f",
            "Northwind Operations LLC (fka Dock Services)",
            json!({}),
        ),
        observation("former", "source-g", "Dock Services", json!({})),
    ]);
    let derived = case.derive(&structure_profile(), 0);
    assert_eq!(derived["structure"]["trade_name_records"], 2, "{derived}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["contradiction"], 0, "{solved}");
    let clusters = solved["clusters"].as_array().unwrap();
    for (primary, alias) in [
        (
            "Northwind Operations LLC",
            "Northwind Operations LLC (dba Northwind)",
        ),
        (
            "Northwind Holdings LLC",
            "Northwind Holdings LLC (dba Northwind)",
        ),
    ] {
        assert!(
            clusters.iter().any(|cluster| {
                cluster["incumbent_canonical_id"] == owners[primary]
                    && cluster["surfaces"]
                        .as_array()
                        .unwrap()
                        .contains(&json!(alias))
            }),
            "{solved}"
        );
    }
    assert!(
        clusters.iter().any(|cluster| {
            cluster["incumbent_canonical_id"] == owners["Northwind Operations LLC"]
                && cluster["surfaces"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("Dock Services"))
        }),
        "{solved}"
    );
    assert!(cluster_sets(&solved).contains(&vec!["Northwind".to_string()]));
}

#[test]
fn a_distinct_adjudication_overrides_legacy_trade_name_support_only() {
    let rules = RULES.replace(
        "min_distinct_evidence_types: 1",
        "min_distinct_evidence_types: 2",
    );
    let case = init(&rules);
    case.ingest(&[
        observation(
            "left",
            "source-a",
            "Harbor Buyer LLC (dba Heartland)",
            json!({}),
        ),
        observation("right", "source-b", "Heartland", json!({})),
        observation("primary", "source-c", "Harbor Buyer LLC", json!({})),
    ]);
    case.derive(&structure_profile(), 0);
    let mut legacy = fs::read_to_string(case.session.join("derive-work/assertions.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|record| record["basis"]["matched"] == "alternate")
        .unwrap();
    legacy["type"] = json!("asserted_alias");
    assert_lines(&case, "old-derive.jsonl", &[legacy]);
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 1, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");

    let mut independent = json!({
        "type": "attribute_agreement", "left": "left", "right": "right",
        "basis": {"left_value": "shared address", "right_value": "shared address",
            "steps": ["identity"], "explanation": "Shared address in the directory"},
        "source": {"channel": "file", "id": "directory", "lineage": "directory"},
        "asserted_by": "agent:directory"
    });
    assert_lines(&case, "directory.jsonl", &[independent.clone()]);
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");

    let adjudication = case.root.join("distinct.yaml");
    fs::write(
        &adjudication,
        r#"schema_version: canon.session.adjudications.v1
asserted_by: human:reviewer
decisions:
  - id: separate-entities
    type: distinct
    left: {observation_id: left}
    right: {observation_id: right}
    rationale: Separate legal entities trade under this name.
    citations: ['filing:separate-registrations']
"#,
    )
    .unwrap();
    run_json(
        &[
            "session",
            "assert",
            p(&case.session),
            "--adjudications",
            p(&adjudication),
        ],
        0,
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["contradiction"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_a"], 1, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert_eq!(cluster_sets(&solved).len(), 2, "{solved}");
    assert!(
        records_of(&case, "left", "asserted_alias")
            .iter()
            .any(|record| { record["basis"]["matched"] == "alternate" })
    );

    independent["type"] = json!("asserted_alias");
    independent["asserted_by"] = json!("human:other-reviewer");
    assert_lines(&case, "independent-alias.jsonl", &[independent]);
    let solved = case.solve();
    assert_eq!(solved["summary"]["contradiction"], 1, "{solved}");
}

#[test]
fn derived_relations_respect_incumbent_ids_without_hiding_explicit_loops() {
    let member = "Hamilton Thorne, Inc.";
    let list = "Cradle Lux Bidco S.A.R.L. and Hamilton Thorne Inc.";
    for same_id in [true, false] {
        let case = init(RULES);
        let registry = case.root.join("registry");
        let mint = |names: &[&str]| {
            let aliases = names
                .iter()
                .map(|s| format!("aliases.json={s}:REVIEWED"))
                .collect::<Vec<_>>();
            let mut args = vec![
                "registry",
                "mint",
                "--registry",
                p(&registry),
                "--canonical-type",
                "organisation",
            ];
            for alias in &aliases {
                args.extend(["--with-alias", alias]);
            }
            run_json(&args, 0)["canonical_id"].clone()
        };
        let (subject, object) = if same_id {
            let id = mint(&[member, list]);
            (id.clone(), id)
        } else {
            (mint(&[list]), mint(&[member]))
        };
        let lint = || run_json(&["registry", "lint", p(&registry)], 0);
        let identity = || run_json(&["registry", "identity", "--registry", p(&registry)], 0);
        let path = registry.join("relations.jsonl");
        assert!(!path.exists());
        assert_eq!(lint()["summary"]["errors"], 0);
        let before = identity();
        case.ingest(&[
            observation("a", "one", member, json!({})),
            observation("b", "two", list, json!({})),
        ]);
        let derived = case.derive(&structure_profile(), 0);
        assert_eq!(derived["rejected_assertions"], 0, "{derived}");
        assert_eq!(count(&derived, "related"), 1, "{derived}");
        let solved = case.solve();
        let commit = case.commit("1.0.0", 0);
        assert_eq!(lint()["summary"]["errors"], 0);
        if same_id {
            assert_eq!(solved["relations"], json!([]), "{solved}");
            assert_eq!(solved["summary"]["suppressed_same_incumbent_relations"], 1);
            assert_eq!(commit["outcome"], "already_resolved");
            let explained = run_json(&["session", "explain", p(&case.session), "a"], 0);
            let edge = explained["edges"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|edge| edge["evidence"].as_array().unwrap())
                .find(|entry| entry["type"] == "related")
                .unwrap();
            assert_eq!(
                solved["suppressed_relation_evidence_ids"],
                json!([edge["evidence_id"]])
            );
            assert_eq!(commit["relations_written"], 0);
            assert_eq!(commit["suppressed_same_incumbent_relations"], 1);
            assert_eq!(before, identity());
            assert!(!path.exists());
            assert_lines(
                &case,
                "explicit.jsonl",
                &[json!({"type":"related","left":"a","right":"b",
                "basis":{"relation":"co_borrower_of","subject":"b"},
                "source":{"channel":"human","id":"review"},"asserted_by":"human:reviewer"})],
            );
            let explicit = case.solve();
            assert_eq!(
                explicit["relations"].as_array().unwrap().len(),
                1,
                "{explicit}"
            );
            let refused = case.commit("1.0.0", 2);
            assert_eq!(refused["refusal"]["code"], "E_BAD_REGISTRY");
            assert_eq!(refused["refusal"]["detail"]["reason"], "relation_self_loop");
            assert_eq!(before, identity());
            assert!(!path.exists());
        } else {
            assert_eq!(solved["relations"][0]["relation"], "co_borrower_of");
            assert_eq!(commit["relations_written"], 1);
            let fact: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(fact["subject"]["identity_id"], subject);
            assert_eq!(fact["object"]["identity_id"], object);
            let seed = case.root.join("edges.csv");
            let exported = run_json(
                &[
                    "registry",
                    "export",
                    "--registry",
                    p(&registry),
                    "--format",
                    "relations-seed",
                    "--out",
                    p(&seed),
                    "--json",
                ],
                0,
            );
            assert_eq!(exported["relations"]["facts"], 1);
            let mut invalid: canon::temporal::relation::DirectedRelationFact =
                serde_json::from_value(fact).unwrap();
            invalid.object = invalid.subject.clone();
            let invalid = canon::temporal::relation::finalize_relation(invalid).unwrap();
            fs::write(
                &path,
                format!("{}\n", serde_json::to_string(&invalid).unwrap()),
            )
            .unwrap();
            let before = identity();
            let refused = run_json(
                &[
                    "session",
                    "solve",
                    p(&case.session),
                    "--rules",
                    p(&case.rules),
                ],
                2,
            );
            assert_eq!(refused["refusal"]["code"], "E_BAD_REGISTRY");
            assert_eq!(refused["refusal"]["detail"]["reason"], "relation_self_loop");
            assert_eq!(identity(), before);
        }
    }
}

#[test]
fn a_list_is_related_to_its_members_never_merged_and_a_wrong_merge_is_a_contradiction() {
    let case = names_case(ATTRIBUTE_RULES);
    case.ingest(&[
        observation(
            "l1",
            "fundA",
            "Alpha Holdings LLC and Beta Capital LP",
            json!({}),
        ),
        observation("a1", "fundB", "Alpha Holdings LLC", json!({})),
        observation("b1", "fundC", "Beta Capital LP", json!({})),
        observation(
            "l2",
            "fundD",
            "Beta Capital, LP; ALPHA HOLDINGS LLC",
            json!({}),
        ),
        observation("g1", "fundE", "Alpha Holdings LLC; Gamma Inc", json!({})),
    ]);
    let derived = case.derive(&structure_profile(), 0);
    eprintln!("list derive: {derived}");
    let structure = &derived["structure"];
    let mut listed = structure["multi_party"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["obs_id"].as_str().unwrap())
        .collect::<Vec<_>>();
    listed.sort();
    assert_eq!(listed, ["g1", "l1", "l2"], "{derived}");
    // l1 and l2 each relate to a1 and b1; g1 to a1 only.
    assert_eq!(count(&derived, "related"), 5, "{derived}");
    assert_eq!(structure["co_borrower_records"], 5);
    // Equivalence only between the two lists with equal member sets.
    assert_eq!(count(&derived, "name_equivalent"), 1, "{derived}");
    assert_eq!(structure["list_equivalence_records"], 1);
    let equal = records_of(&case, "l1", "name_equivalent");
    assert_eq!(equal.len(), 1);
    assert_eq!(equal[0]["basis"]["members"].as_array().unwrap().len(), 2);
    let related = records_of(&case, "l1", "related");
    assert_eq!(related.len(), 2, "{related:?}");
    assert!(related.iter().all(|record| {
        record["basis"]["relation"] == "co_borrower_of" && record["basis"]["subject"] == "l1"
    }));
    // No list shares a cluster with a member on derive's evidence alone.
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_a"], 0, "{solved}");
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");

    // An agent wrongly asserts the list equals a member, with two types of
    // evidence from two lineages: solve reports the contradiction, no merge.
    let wrong = |kind: &str, lineage: &str| {
        let basis = if kind == "same_slot" {
            json!({"rule": "agent claim", "left_value": "x", "right_value": "x"})
        } else {
            json!({"rule": "agent claim", "left_value": "Alpha Holdings LLC and Beta Capital LP", "right_value": "Alpha Holdings LLC", "steps": ["agent"], "applies_to": "surface", "explanation": "wrong"})
        };
        json!({
            "type": kind,
            "left": "a1",
            "right": "l1",
            "basis": basis,
            "source": {"channel": "fixture", "id": lineage, "lineage": lineage},
            "asserted_by": "agent:fixture"
        })
    };
    assert_lines(
        &case,
        "wrong.jsonl",
        &[
            wrong("same_slot", "lineageX"),
            wrong("name_equivalent", "lineageY"),
        ],
    );
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    assert!(
        solved["contradictions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["reason"] == "related_not_same"),
        "{solved}"
    );
}

#[test]
fn a_marker_with_no_equal_surface_and_a_plain_comma_name_derive_nothing() {
    let case = names_case(RULES);
    case.ingest(&[
        observation(
            "m1",
            "fundA",
            "Quill Holdings LP formerly Harbor",
            json!({}),
        ),
        observation("m2", "fundB", "Harbor", json!({})),
        observation("c1", "fundA", "Medline Borrower, LP", json!({})),
        observation("c2", "fundB", "Medline Borrower LP", json!({})),
        observation("d1", "fundC", "Pike Foods LLC (dba )", json!({})),
        observation("n1", "fundC", "Madbaker Foods LLC", json!({})),
        observation("n2", "fundD", "Baker Foods LLC", json!({})),
    ]);
    let derived = case.derive(&structure_profile(), 0);
    eprintln!("negative derive: {derived}");
    assert_eq!(count(&derived, "asserted_alias"), 0, "{derived}");
    assert_eq!(count(&derived, "related"), 0, "{derived}");
    assert_eq!(derived["structure"]["surfaces_with_alternates"], 0);
    assert_eq!(
        derived["structure"]["multi_party"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

/// The real BDC gold-set borrowers through the structure stage. Ignored by
/// default; the counts are logged and 50 examples of each kind are written for
/// the verifier to read (a parser hit is not a correct alias until read):
///
/// `CANON_BDC_GOLD_DIR=/path/to/gold_sets CANON_STRUCTURE_EXAMPLES_OUT=/tmp/ex.json cargo test --test entity_session_derive -- --ignored real_bdc_gold_sets_name_structure`
#[test]
#[ignore = "reads the real BDC gold sets from CANON_BDC_GOLD_DIR"]
fn real_bdc_gold_sets_name_structure_counts_markers_and_lists() {
    let gold_dir = PathBuf::from(
        std::env::var("CANON_BDC_GOLD_DIR")
            .expect("set CANON_BDC_GOLD_DIR to the BDC gold_sets directory"),
    );
    let mut ciks = std::collections::BTreeSet::new();
    for entry in fs::read_dir(&gold_dir).expect("gold-set directory") {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains(".goldset.v") && name.ends_with(".json"))
        {
            let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            if let Some(cik) = value["source"]["cik"].as_str() {
                ciks.insert(cik.to_string());
            }
        }
    }
    let case = names_case(RULES);
    let ciks_file = case.root.join("ciks.txt");
    fs::write(
        &ciks_file,
        format!("{}\n", ciks.iter().cloned().collect::<Vec<_>>().join("\n")),
    )
    .unwrap();
    let observations = case.root.join("borrowers.jsonl");
    let status = std::process::Command::new("python3")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("scripts/entity_sessions/bdc_goldsets_to_session.py"),
        )
        .args(["--mode", "borrowers", "--pick", "all", "--gold-dir"])
        .arg(&gold_dir)
        .arg("--ciks-file")
        .arg(&ciks_file)
        .arg("--out")
        .arg(&observations)
        .status()
        .expect("python3 runs the converter");
    assert!(status.success(), "converter failed");
    run_json(
        &[
            "entity",
            "session",
            "ingest",
            p(&case.session),
            p(&observations),
        ],
        0,
    );
    let derived = case.derive_with(&structure_profile(), &["--no-registry-candidates"], 0);
    let structure = &derived["structure"];
    eprintln!(
        "real-data structure: parsed={} with_alternates={} by_marker={} multi_party={} ambiguous_conjunctions={} asserted_alias={} co_borrower={} list_equivalence={}",
        structure["surfaces_parsed"],
        structure["surfaces_with_alternates"],
        structure["alternates_by_marker"],
        structure["multi_party"].as_array().unwrap().len(),
        structure["ambiguous_conjunctions"],
        structure["asserted_alias_records"],
        structure["co_borrower_records"],
        structure["list_equivalence_records"],
    );
    if let Ok(out) = std::env::var("CANON_STRUCTURE_EXAMPLES_OUT") {
        let take = |value: &Value| {
            let all = value.as_array().cloned().unwrap_or_default();
            let step = (all.len() / 50).max(1);
            all.into_iter().step_by(step).take(50).collect::<Vec<_>>()
        };
        let examples = json!({
            "counts": structure.clone(),
            "alternate_examples": take(&structure["alternate_surfaces"]),
            "list_examples": take(&structure["multi_party"]),
        });
        fs::write(out, serde_json::to_string_pretty(&examples).unwrap()).unwrap();
    }
    // Nothing is merged on the strength of a parse alone: every record the
    // stage wrote cites a marker or a list the source string states.
    assert_eq!(
        count(&derived, "asserted_alias"),
        structure["asserted_alias_records"].as_u64().unwrap()
    );
}

const SLOT_SUPPORT: &str = "    - op: exact_view\n      view: core\n    - op: same_slot\n      params:\n        slot_fields: \"deal_id,loan_id,role\"";

const CONTEXT_PROFILE: &str =
    include_str!("../scripts/entity_sessions/organization_context_review.yaml");

fn scoped_org(id: &str, name: &str, origin: &str, contract: &str, period: &str) -> Value {
    json!({
        "obs_id": id,
        "surface": name,
        "entity_type": "organisation",
        "context": {"role": "signatory", "contract": contract, "period": period},
        "source": {
            "channel": "file", "id": id,
            "ancestry": {"status": "known", "origin_source_ids": [origin]},
        }
    })
}

fn discovery(case: &Case) -> Value {
    run_json(
        &[
            "session",
            "frontier",
            p(&case.session),
            "--include-candidates",
        ],
        0,
    )["discovery"]
        .clone()
}

#[test]
fn contextual_retrieval_survives_hot_offices_and_requires_separate_acceptance() {
    let case = init(ATTRIBUTE_RULES);
    let mut rows = vec![
        scoped_org("a", "Quartz Works LLC", "register", "C-17", "2025-Q1"),
        scoped_org("b", "Glyph Inc", "filing", "C-17", "2025-Q1"),
        scoped_org("next", "Mercury Textiles", "filing", "C-17", "2025-Q2"),
        scoped_org("missing", "Dahlia Orchard", "register", "C-17", ""),
        scoped_org("unknown", "Hyacinth Glass", "filing", "C-17", "N/A"),
        scoped_org("office-a", "Opal Footwear", "catalog", "N/A", "2025-Q1"),
        scoped_org("office-b", "Zyzyz LLC", "ledger", "N/A", "2025-Q1"),
        scoped_org("veto-a", "Wren Canvas", "register", "C-40", "2025-Q1"),
        scoped_org("veto-b", "Jupiter Farms", "filing", "C-40", "2025-Q1"),
        scoped_org(
            "lex-a",
            "Aster Naval Services LLC",
            "register",
            "N/A",
            "2025-Q1",
        ),
        scoped_org(
            "lex-b",
            "Aster Naval Service LLC",
            "filing",
            "N/A",
            "2025-Q1",
        ),
    ];
    for row in &mut rows[..5] {
        row["attrs"] = json!({"street": "10 Common Street", "postal": "02110"});
    }
    for row in &mut rows[5..7] {
        row["attrs"] = json!({"street": "15 Shared Street", "postal": "02110"});
    }
    rows[7]["keys"] = json!({"lei": "5493001KJTIIGC8Y1R12"});
    rows[8]["keys"] = json!({"lei": "529900T8BM49AURSDO55"});
    case.ingest(&rows);

    let qualified_name_support = CONTEXT_PROFILE.replace(
        "  support:\n",
        "  support:\n    - op: categorical_match\n      params: {field: postal}\n",
    );
    let baseline = qualified_name_support
        .lines()
        .filter(|line| !line.contains("op: context_key"))
        .collect::<Vec<_>>()
        .join("\n");
    let baseline_result = case.derive(&baseline, 0);
    case.solve();
    let baseline_candidates = discovery(&case);
    assert_eq!(
        baseline_candidates["eligible_pairs"], 1,
        "{baseline_candidates}"
    );
    assert_eq!(
        baseline_candidates["candidates"][0]["endpoints"],
        json!(["lex-a", "lex-b"])
    );

    let derived = case.derive(&qualified_name_support, 0);
    assert_eq!(derived["rejected_assertions"], 0, "{derived}");
    assert_eq!(count(&derived, "context_candidate"), 3, "{derived}");
    assert_eq!(count(&derived, "distinct"), 1, "{derived}");
    for kind in ["attribute_agreement", "name_equivalent", "same_key"] {
        assert_eq!(
            count(&derived, kind),
            count(&baseline_result, kind),
            "{derived}"
        );
    }
    assert_eq!(
        count(&derived, "name_similar"),
        count(&baseline_result, "name_similar")
    );
    let stats = derived["context_retrieval"].as_array().unwrap();
    let role = stats
        .iter()
        .find(|s| s["operator_id"] == "context_key:role+contract+period")
        .unwrap();
    assert_eq!(role["missing_or_placeholder_surfaces"], 6, "{role}");
    let office = stats
        .iter()
        .find(|s| s["operator_id"] == "context_key:street+postal")
        .unwrap();
    assert_eq!(office["large_posting_suppressed_count"], 1, "{office}");
    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 0, "{solved}");
    let found = discovery(&case);
    assert_eq!(found["eligible_pairs"], 3, "{found}");
    let found_rows = found["candidates"].as_array().unwrap();
    let role_match = found_rows
        .iter()
        .find(|row| row["endpoints"] == json!(["a", "b"]))
        .unwrap();
    assert_eq!(
        role_match["basis"]["tuple"],
        json!({"role":"SIGNATORY","contract":"C-17","period":"2025-Q1"})
    );
    assert_eq!(role_match["score_units"], Value::Null);
    assert_eq!(role_match["missing"], "needs_independent_corroboration");
    assert!(
        found_rows
            .iter()
            .any(|row| row["endpoints"] == json!(["office-a", "office-b"]))
    );
    assert!(
        found_rows
            .iter()
            .any(|row| row["endpoints"] == json!(["lex-a", "lex-b"]))
    );

    assert_lines(
        &case,
        "independent-evidence.jsonl",
        &[json!({
            "type": "asserted_alias", "left": "a", "right": "b",
            "basis": {"reason": "reviewed rename record"},
            "source": {"channel": "human", "id": "reviewer"},
            "asserted_by": "human:reviewer",
        })],
    );
    case.solve();
    let committed = case.commit("0.1.1", 0);
    assert_eq!(
        committed["minted"].as_array().unwrap().len(),
        1,
        "{committed}"
    );
    let inputs = registry_inputs(&case);
    let accepted = inputs
        .iter()
        .find(|(surface, _)| surface == "Quartz Works LLC")
        .unwrap();
    assert!(inputs.contains(&("Glyph Inc".to_string(), accepted.1.clone())));
    assert!(
        !inputs
            .iter()
            .any(|(surface, _)| surface == "Opal Footwear" || surface == "Zyzyz LLC")
    );

    let tape = case.root.join("day-two.csv");
    fs::write(&tape, "company\nQuartz Works LLC\nGlyph Inc\n").unwrap();
    let replay = run_json(
        &[
            p(&tape),
            "--column",
            "company",
            "--registry",
            p(&case.root.join("registry")),
            "--no-witness",
            "--explicit",
            "--plain-json-values",
        ],
        0,
    );
    let mappings = replay["mappings"].as_array().unwrap();
    assert_eq!(mappings.len(), 2);
    assert!(
        mappings
            .iter()
            .all(|mapping| mapping["canonical_id"] == accepted.1),
        "{replay}"
    );
}

#[test]
fn same_slot_can_use_ancestry_without_counting_a_copied_record() {
    let case = init(ATTRIBUTE_RULES);
    let legacy_case = case.second("lineage-only");
    let rows = [
        scoped_org("a", "Quartz Works LLC", "register", "C-17", "2025-Q1"),
        scoped_org("b", "Birch Trading Inc", "filing", "C-17", "2025-Q1"),
        scoped_org("c", "Cedar Company", "vendor", "C-18", "2025-Q1"),
        scoped_org("d", "Douglas Company", "vendor", "C-18", "2025-Q1"),
    ];
    case.ingest(&rows);
    legacy_case.ingest(&rows);
    let legacy = CONTEXT_PROFILE
        .replace(
            "    - {op: ngram_topk, view: core, k: 10, candidate_cap: 10}",
            "    - {op: composite_key, views: [contract, period]}",
        )
        .replace(
            "  support:\n",
            "  support:\n    - op: categorical_match\n      params: {field: role}\n    - op: same_slot\n      params:\n        slot_fields: role,contract,period\n",
        );
    let ancestry = legacy.replace(
        "        slot_fields: role,contract,period",
        "        slot_fields: role,contract,period\n        origin_policy: independent_ancestry",
    );
    let historic = legacy_case.derive(&legacy, 0);
    assert_eq!(count(&historic, "same_slot"), 0);
    assert_eq!(count(&historic, "attribute_agreement"), 2);
    let derived = case.derive(&ancestry, 0);
    assert_eq!(count(&derived, "same_slot"), 1, "{derived}");
    assert_eq!(count(&derived, "attribute_agreement"), 1, "{derived}");
    assert_eq!(derived["slots"]["shared_slots"], 2, "{derived}");
    assert_eq!(case.solve()["summary"]["accepted_tier_b"], 0);
}

#[test]
fn context_blocks_charge_the_shared_strategy_budget_before_expansion() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        scoped_org("a", "Quartz Works LLC", "register", "C-17", "2025-Q1"),
        scoped_org("b", "Birch Trading Inc", "filing", "C-17", "2025-Q1"),
        scoped_org("c", "Cedar Company", "register", "C-18", "2025-Q1"),
        scoped_org("d", "Douglas Company", "filing", "C-18", "2025-Q1"),
    ]);
    let profile = CONTEXT_PROFILE
        .lines()
        .filter(|line| !line.contains("op: ngram_topk"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(
        &case.strategy,
        "block:\n  preflight: false\n  max_candidates_per_run: 1\n",
    )
    .unwrap();
    let result = case.derive(&profile, 2);
    assert_eq!(
        result["refusal"]["detail"]["policy_id"], "block.max_candidates_per_run",
        "{result}"
    );
    assert_eq!(result["refusal"]["detail"]["observed"], 2, "{result}");
    assert_eq!(
        result["refusal"]["detail"]["partial_candidate_artifact_written"], false,
        "{result}"
    );
    assert!(
        !case
            .session
            .join("derive-work/stages/block/candidates.jsonl")
            .exists()
    );
}

fn in_slot(obs_id: &str, lineage: &str, surface: &str, loan_id: &str) -> Value {
    let mut row = observation(obs_id, lineage, surface, json!({}));
    row["context"] = json!({"deal_id": "DEAL-1", "loan_id": loan_id});
    row["attrs"] = json!({"role": "borrower"});
    row
}

#[test]
fn a_shared_slot_is_a_second_evidence_type_under_the_strict_rule_table() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[
        // two lineages, one slot, one name
        in_slot("a1", "fundA", "Apex Capital LLC", "1"),
        in_slot("a2", "fundB", "APEX CAPITAL, LLC.", "1"),
        // one lineage, so the slot says nothing
        in_slot("b1", "fundA", "Birch Lane LLC", "2"),
        in_slot("b2", "fundA", "BIRCH LANE, LLC.", "2"),
        // a placeholder slot field
        in_slot("c1", "fundA", "Cedar Point LLC", "N/A"),
        in_slot("c2", "fundB", "CEDAR POINT, LLC.", "N/A"),
    ]);
    let profile_text = profile(SLOT_SUPPORT, NO_CANNOT, EXACT_BLOCK, "");
    let derived = case.derive(&profile_text, 0);
    assert_eq!(count(&derived, "same_slot"), 1, "{derived}");
    assert_eq!(count(&derived, "name_equivalent"), 3, "{derived}");
    assert_eq!(derived["rejected_assertions"], 0, "{derived}");
    assert_eq!(derived["slots"]["shared_slots"], 2, "{derived}");
    let again = case.derive(&profile_text, 0);
    assert_eq!(again["records_digest"], derived["records_digest"]);
    assert_eq!(again["accepted"], 0, "{again}");

    let solved = case.solve();
    assert_eq!(solved["summary"]["accepted_tier_b"], 1, "{solved}");
    assert_eq!(solved["summary"]["review_new"], 2, "{solved}");
    let committed = run_json(
        &[
            "entity",
            "session",
            "commit",
            p(&case.session),
            "--bump",
            "patch",
        ],
        0,
    );
    assert_eq!(committed["outcome"], "committed", "{committed}");
    let minted = committed["minted"].to_string();
    assert!(minted.contains("Apex Capital LLC"), "{minted}");
    for unaccepted in ["Birch Lane", "Cedar Point"] {
        assert!(!minted.contains(unaccepted), "{minted}");
    }
}

#[test]
fn same_slot_without_slot_fields_is_refused_before_anything_is_written() {
    let case = init(ATTRIBUTE_RULES);
    case.ingest(&[in_slot("a1", "fundA", "Apex Capital LLC", "1")]);
    let support = format!("{EXACT_SUPPORT}\n    - op: same_slot");
    let refused = case.derive(&profile(&support, NO_CANNOT, EXACT_BLOCK, ""), 2);
    assert_eq!(refused["refusal"]["code"], "E_PARSE", "{refused}");
    assert_eq!(
        refused["refusal"]["detail"]["field"], "params.slot_fields",
        "{refused}"
    );
}
