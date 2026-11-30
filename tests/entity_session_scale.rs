#![forbid(unsafe_code)]

//! Session commands at the reference size, on SYNTHETIC data.
//!
//! 150,883 observations over 10,000 surfaces, 300,000 evidence records, 50
//! ingest shards, from a fixed generator. Every number this test prints is a
//! synthetic measurement on the machine that ran it; none is a run on real
//! observations.
//!
//! The reference-size test is ignored by default: it takes minutes. Run it on
//! the release binary:
//!
//! ```text
//! cargo test --release --features integration --test entity_session_scale -- --ignored --nocapture
//! ```
//!
//! A second test runs the same generator and flow on 5,000 observations in the
//! ordinary suite, so the flow cannot rot unnoticed, and holds `solve.json` to
//! the bytes 0.19.0 wrote.

use canon::entity::{
    publication::open_current_stream_generation, session::SESSION_SOLVE_STREAM_ID,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use tempfile::TempDir;

/// Spellings per synthetic entity: surfaces 3k, 3k+1 and 3k+2 are one entity.
const SPELLINGS: usize = 3;
/// Every surface has at least this many observations, which the evidence
/// generator relies on when it picks an observation of a surface.
const MIN_OBSERVATIONS_PER_SURFACE: usize = 15;

#[derive(Clone, Copy)]
struct Shape {
    observations: usize,
    surfaces: usize,
    evidence_records: usize,
    ingest_shards: usize,
    assert_files: usize,
}

const REFERENCE: Shape = Shape {
    observations: 150_883,
    surfaces: 10_000,
    evidence_records: 300_000,
    ingest_shards: 50,
    assert_files: 10,
};

const SMALL: Shape = Shape {
    observations: 5_000,
    surfaces: 333,
    evidence_records: 10_000,
    ingest_shards: 5,
    assert_files: 2,
};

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

fn p(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

struct Measured {
    step: String,
    wall: Duration,
    /// Peak resident memory of the canon process, when `/usr/bin/time` could
    /// report it.
    peak_bytes: Option<u64>,
    stdout: Vec<u8>,
}

/// Run canon under `/usr/bin/time` so the peak memory of the child is known.
fn measure(step: &str, args: &[&str]) -> Measured {
    let canon = env!("CARGO_BIN_EXE_canon");
    let flag = if cfg!(target_os = "macos") {
        "-l"
    } else {
        "-v"
    };
    let timed = Path::new("/usr/bin/time").exists();
    let mut command = if timed {
        let mut command = Command::new("/usr/bin/time");
        command.arg(flag).arg(canon);
        command
    } else {
        Command::new(canon)
    };
    let start = Instant::now();
    let output = command.args(args).output().expect("canon runs");
    let wall = start.elapsed();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        output.status.success(),
        "{step}: args={args:?} stdout={} stderr={stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    Measured {
        step: step.to_string(),
        wall,
        peak_bytes: timed.then(|| peak_bytes(&stderr)).flatten(),
        stdout: output.stdout,
    }
}

/// macOS prints bytes ("123456  maximum resident set size"); GNU time prints
/// kilobytes ("Maximum resident set size (kbytes): 1234").
fn peak_bytes(stderr: &str) -> Option<u64> {
    for line in stderr.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_suffix("maximum resident set size") {
            return rest.trim().parse().ok();
        }
        if let Some(rest) = line.strip_prefix("Maximum resident set size (kbytes):") {
            return rest.trim().parse::<u64>().ok().map(|kb| kb * 1024);
        }
    }
    None
}

/// Observation `j` carries surface `j % surfaces`. The first spelling of every
/// entity carries a CIK.
fn observation(shape: Shape, j: usize) -> String {
    let surface_index = j % shape.surfaces;
    let keys = if surface_index.is_multiple_of(SPELLINGS) {
        json!({"cik": format!("{}", 1_000_000 + surface_index)})
    } else {
        json!({})
    };
    let lineage = format!("source-{:02}", j % 20);
    json!({
        "obs_id": format!("o{j}"),
        "entity_type": "org",
        "surface": format!("Synthetic Holdings {surface_index:05} LLC"),
        "keys": keys,
        "source": {"channel": "synthetic", "id": lineage, "lineage": lineage}
    })
    .to_string()
}

/// Evidence record `k` links two adjacent spellings of one entity. Rounds
/// alternate `name_equivalent` and `same_slot`, each type under its own
/// lineages, and the two observation ids move with the round so that no two
/// records are the same.
fn evidence(shape: Shape, k: usize) -> String {
    let entities = shape.surfaces / SPELLINGS;
    let entity = k % entities;
    let pair = (k / entities) % 2;
    let round = k / (entities * 2);
    let left = entity * SPELLINGS + pair + shape.surfaces * (round % MIN_OBSERVATIONS_PER_SURFACE);
    let right = entity * SPELLINGS
        + pair
        + 1
        + shape.surfaces * ((round / MIN_OBSERVATIONS_PER_SURFACE) % MIN_OBSERVATIONS_PER_SURFACE);
    let (kind, basis) = if round.is_multiple_of(2) {
        (
            "name_equivalent",
            json!({"rule": "synthetic", "left_value": "x", "right_value": "x", "steps": ["casefold"]}),
        )
    } else {
        (
            "same_slot",
            json!({"rule": "synthetic slot", "left_value": format!("slot-{entity}"), "right_value": format!("slot-{entity}")}),
        )
    };
    let lineage = format!("{kind}-{}", round % 3);
    json!({
        "type": kind,
        "left": format!("o{left}"),
        "right": format!("o{right}"),
        "basis": basis,
        "source": {"channel": "synthetic", "id": format!("{lineage}-{k}"), "lineage": lineage},
        "asserted_by": "agent:synthetic"
    })
    .to_string()
}

fn write_lines(path: &Path, lines: impl Iterator<Item = String>) {
    let mut text = String::new();
    for line in lines {
        text.push_str(&line);
        text.push('\n');
    }
    fs::write(path, text).expect("fixture file");
}

struct Report {
    table: Vec<Measured>,
    ingest_seconds: Vec<f64>,
    solve: Value,
    /// BLAKE3 of the published `solve/solve.json` bytes.
    solve_hash: String,
    commit: Value,
}

impl Report {
    fn total(&self, prefix: &str) -> f64 {
        self.table
            .iter()
            .filter(|row| row.step.starts_with(prefix))
            .map(|row| row.wall.as_secs_f64())
            .sum()
    }

    fn peak(&self, prefix: &str) -> Option<u64> {
        self.table
            .iter()
            .filter(|row| row.step.starts_with(prefix))
            .filter_map(|row| row.peak_bytes)
            .max()
    }
}

fn megabytes(bytes: Option<u64>) -> String {
    bytes.map_or_else(
        || "n/a".to_string(),
        |b| format!("{:.0}", b as f64 / 1_048_576.0),
    )
}

/// `init -> ingest (per shard) -> assert (per file) -> solve -> status ->
/// commit` through the public binary, each step timed.
fn run_session(shape: Shape) -> Report {
    assert!(shape.observations >= shape.surfaces * MIN_OBSERVATIONS_PER_SURFACE);
    let temp = TempDir::new().expect("tempdir");
    let root = temp.path();
    let map = root.join("registries.yaml");
    fs::write(
        &map,
        format!(
            "version: canon.session.registries.v1\nkinds:\n  org:\n    registry: {}\n    registry_id: orgs\n    prefix: ORG\n    zero_pad: 6\n    canonical_type: org\n    alias_file: aliases.json\n",
            root.join("org").display()
        ),
    )
    .expect("registries map");
    let rules = root.join("rules.yaml");
    fs::write(&rules, RULES).expect("rules");
    let session = root.join("session");

    let mut table = vec![measure(
        "init",
        &[
            "session",
            "init",
            "--goal",
            "synthetic scale",
            "--work-dir",
            p(&session),
            "--registries",
            p(&map),
        ],
    )];

    let per_shard = shape.observations.div_ceil(shape.ingest_shards);
    let mut ingest_seconds = Vec::new();
    for shard in 0..shape.ingest_shards {
        let file = root.join(format!("observations-{shard:02}.jsonl"));
        let from = shard * per_shard;
        let to = ((shard + 1) * per_shard).min(shape.observations);
        write_lines(&file, (from..to).map(|j| observation(shape, j)));
        let measured = measure(
            &format!("ingest {:02}", shard + 1),
            &["session", "ingest", p(&session), p(&file)],
        );
        ingest_seconds.push(measured.wall.as_secs_f64());
        table.push(measured);
    }

    let per_file = shape.evidence_records.div_ceil(shape.assert_files);
    for index in 0..shape.assert_files {
        let file = root.join(format!("evidence-{index:02}.jsonl"));
        let from = index * per_file;
        let to = ((index + 1) * per_file).min(shape.evidence_records);
        write_lines(&file, (from..to).map(|k| evidence(shape, k)));
        table.push(measure(
            &format!("assert {:02}", index + 1),
            &["session", "assert", p(&session), p(&file)],
        ));
    }

    table.push(measure(
        "solve",
        &["session", "solve", p(&session), "--rules", p(&rules)],
    ));
    let solve = serde_json::from_slice(&table[table.len() - 1].stdout).expect("solve JSON");
    let solve_snapshot =
        open_current_stream_generation(&session, SESSION_SOLVE_STREAM_ID).expect("solve stream");
    let solve_hash = blake3::hash(
        solve_snapshot
            .read_logical_file("solve/solve.json")
            .expect("solve artifact"),
    )
    .to_hex()
    .to_string();
    table.push(measure("status", &["session", "status", p(&session)]));
    table.push(measure(
        "commit",
        &["session", "commit", p(&session), "--bump", "patch"],
    ));
    let commit = serde_json::from_slice(&table[table.len() - 1].stdout).expect("commit JSON");

    Report {
        table,
        ingest_seconds,
        solve,
        solve_hash,
        commit,
    }
}

/// The spellings of every entity end in one cluster, and every cluster is
/// committed.
fn assert_resolved(shape: Shape, report: &Report) {
    let summary = &report.solve["summary"];
    assert_eq!(summary["node_count"], shape.surfaces, "{summary}");
    assert_eq!(
        summary["cluster_count"],
        shape.surfaces.div_ceil(SPELLINGS),
        "{summary}"
    );
    assert_eq!(report.commit["outcome"], "committed", "{}", report.commit);
}

#[test]
fn a_small_synthetic_session_resolves_every_entity() {
    let report = run_session(SMALL);
    assert_resolved(SMALL, &report);
    // Recorded on the released 0.19.0 binary, before the bd-vdcw.33
    // performance work, and equal across two runs in different directories. A
    // change here means solve output changed.
    assert_eq!(
        report.solve_hash,
        "0ad27837a9ce96b93a38bedf48224caf03cdf2be1c6d796e7408b1093c77907e"
    );
}

#[test]
#[ignore = "minutes; cargo test --release --features integration --test entity_session_scale -- --ignored --nocapture"]
fn synthetic_reference_size_session_stays_within_the_budget() {
    let shape = REFERENCE;
    let report = run_session(shape);

    // The table. SYNTHETIC: generated data, this machine, this build.
    eprintln!(
        "SYNTHETIC session scale: observations={} surfaces={} evidence={} ingest_shards={} profile={}",
        shape.observations,
        shape.surfaces,
        shape.evidence_records,
        shape.ingest_shards,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    eprintln!("step            wall_s   peak_mb");
    for row in &report.table {
        if row.step.starts_with("ingest") || row.step.starts_with("assert") {
            continue;
        }
        eprintln!(
            "{:<14} {:>7.2} {:>9}",
            row.step,
            row.wall.as_secs_f64(),
            megabytes(row.peak_bytes)
        );
    }
    for prefix in ["ingest", "assert"] {
        eprintln!(
            "{:<14} {:>7.2} {:>9}",
            format!("{prefix} (all)"),
            report.total(prefix),
            megabytes(report.peak(prefix))
        );
    }
    let ingest = &report.ingest_seconds;
    eprintln!(
        "ingest shard wall_s: 1st={:.2} 10th={:.2} 25th={:.2} 50th={:.2}",
        ingest[0], ingest[9], ingest[24], ingest[49]
    );
    eprintln!("solve summary: {}", report.solve["summary"]);

    assert_resolved(shape, &report);

    // The starting expectations, to beat or justify.
    let overall_peak = report.peak("");
    let mut misses = Vec::new();
    if report.total("ingest") > 120.0 {
        misses.push(format!(
            "ingest of 50 shards took {:.1}s (> 120s)",
            report.total("ingest")
        ));
    }
    if report.total("solve") > 120.0 {
        misses.push(format!("solve took {:.1}s (> 120s)", report.total("solve")));
    }
    if overall_peak.is_some_and(|bytes| bytes > 2 * 1024 * 1024 * 1024) {
        misses.push(format!(
            "peak memory {} MB (> 2048)",
            megabytes(overall_peak)
        ));
    }
    // A first shard this fast would make any ratio noise.
    let first = ingest[0].max(0.25);
    if ingest[49] > 3.0 * first {
        misses.push(format!(
            "50th ingest {:.2}s is more than 3x the 1st {:.2}s",
            ingest[49], ingest[0]
        ));
    }
    assert!(misses.is_empty(), "budget misses: {misses:#?}");
}
