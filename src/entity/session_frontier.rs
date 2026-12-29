#![forbid(unsafe_code)]

//! The session frontier: what the recorded solve still leaves unresolved, as
//! data, and the evidence kinds that would settle each part of it.
//!
//! Like explain, this is a projection over the committed session streams. It
//! re-uses the solve's own `missing` values and explain's observation reader;
//! it does not re-run tier arithmetic and it names evidence types and scopes,
//! never commands, queries or a ranking. Optional lease claims are stored as
//! append-only publication records and do not alter the solve or its frontier.
//! `settles_with` is conditional on the evidence existing: canon does not know
//! that it does.

use crate::{
    Refusal,
    entity::{
        evidence_ir::{EvidenceProvenanceRef, EvidenceTarget},
        publication::{
            EntityPublicationErrorKind, EntityPublicationFileInput, EntityPublicationRequest,
            EntityPublicationUpstreamRef, open_current_stream_generation,
            publish_stream_patch_at_head,
        },
        session::{
            DISCOVERY_ELIGIBILITY_PATH, EvidenceRequirements, SESSION_SOLVE_STREAM_ID,
            SessionSolveArtifact, SessionSolveCluster, read_evidence_as,
        },
        session_explain::{
            ObservationView, explain_refusal, extension_value, open_stream, read_manifest,
            read_observations, read_solve_hashed, stale_reasons,
        },
    },
    session::{
        SESSION_EVIDENCE_STREAM_ID, SESSION_MANIFEST_STREAM_ID, SESSION_OBSERVATIONS_STREAM_ID,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SESSION_FRONTIER_VERSION: &str = "canon.entity.session.frontier.v1";
pub const SESSION_FRONTIER_CLAIMS_VERSION: &str = "canon.entity.session.frontier.claims.v1";

pub const SESSION_FRONTIER_CLAIMS_STREAM_ID: &str = "entity-session-frontier-claims";
const SESSION_FRONTIER_CLAIMS_RECORDS_PATH: &str = "frontier/leases";
const SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS: usize = 64;

const NEEDS_AUTHORITATIVE_KEY: &str = "needs_authoritative_key";
const NEEDS_SECOND_EVIDENCE_TYPE: &str = "needs_second_evidence_type";
const NEEDS_INDEPENDENT_ORIGIN: &str = "needs_independent_origin";
const NEEDS_HUMAN: &str = "needs_human";
const UNKNOWN_SOURCE: &str = "<unknown>";

#[derive(Debug, Clone)]
pub struct SessionFrontierRequest {
    pub session: PathBuf,
    pub seed_entity: Option<String>,
    pub include_candidates: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrontierShard {
    index: u64,
    total: u64,
}

impl FrontierShard {
    pub fn parse(value: &str) -> Result<Self, String> {
        let (index, total) = value
            .split_once('/')
            .ok_or_else(|| "shard must be written as INDEX/TOTAL".to_string())?;
        let index = index
            .parse::<u64>()
            .map_err(|_| "shard index must be a non-negative integer".to_string())?;
        let total = total
            .parse::<u64>()
            .map_err(|_| "shard total must be a positive integer".to_string())?;
        if total == 0 || index >= total {
            return Err("shard index must be smaller than its positive total".to_string());
        }
        Ok(Self { index, total })
    }
}

impl std::str::FromStr for FrontierShard {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionFrontierOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guidance: Option<super::session_guidance::Guidance>,
    pub rules_hash: String,
    pub registry_snapshot: String,
    pub version: String,
    pub solve_hash: String,
    pub coverage: Vec<FrontierCoverage>,
    pub unresolved_keys: Vec<FrontierUnresolvedKey>,
    pub components: Vec<FrontierComponent>,
    /// Stable, bounded work payloads suitable for handing to an agent.
    pub work_items: Vec<FrontierWorkItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery: Option<FrontierDiscovery>,
    pub terminal: Vec<FrontierTerminal>,
    pub history_requests: Vec<FrontierHistoryRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<FrontierSeed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partition: Option<FrontierPartition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierDiscovery {
    pub eligible_pairs: usize,
    pub omitted_pairs: usize,
    pub candidates: Vec<FrontierCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierCandidate {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<super::session_guidance::EvidenceRequest>,
    pub frontier_id: String,
    pub endpoints: [String; 2],
    pub surfaces: [String; 2],
    pub evidence_id: String,
    pub score_units: Option<u32>,
    pub basis: Option<serde_json::Value>,
    pub provenance: Vec<EvidenceProvenanceRef>,
    pub missing: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierPartition {
    pub index: u64,
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierWorkItem {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<super::session_guidance::EvidenceRequest>,
    pub frontier_id: String,
    pub missing: String,
    pub surfaces: Vec<String>,
    pub observations: Vec<FrontierObservation>,
    pub observations_truncated: bool,
    pub incumbent_candidates: Vec<String>,
    pub existing_partial_evidence: Vec<String>,
    pub cannot_link_vetoes: Vec<FrontierCannotLinkVeto>,
    pub needed_evidence_kinds: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requirements: Option<EvidenceRequirements>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hard_stop: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct FrontierCannotLinkVeto {
    pub reason: String,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierObservation {
    pub obs_id: String,
    pub surface: String,
    pub lineages: Vec<String>,
    pub keys: BTreeMap<String, Vec<String>>,
    pub details_truncated: bool,
}

#[derive(Debug, Clone)]
pub struct SessionFrontierClaimRequest {
    pub session: PathBuf,
    pub worker: String,
    pub limit: usize,
    pub ttl_secs: u64,
    pub include_candidates: bool,
}

#[derive(Debug, Clone)]
pub struct SessionFrontierReleaseRequest {
    pub session: PathBuf,
    pub claim_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionFrontierClaimOutput {
    pub version: String,
    pub solve_hash: String,
    pub claim_id: Option<String>,
    pub worker: String,
    pub expires_at_unix_secs: Option<u64>,
    pub frontier_ids: Vec<String>,
    pub work_items: Vec<FrontierWorkItem>,
    pub unresolved_keys: Vec<FrontierUnresolvedKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidates: Option<Vec<FrontierCandidate>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionFrontierReleaseOutput {
    pub version: String,
    pub claim_id: String,
    pub released: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum FrontierClaimEvent {
    Attempts {
        entries: Vec<super::session_guidance::Attempt>,
    },
    Claim {
        claim_id: String,
        worker: String,
        solve_hash: String,
        frontier_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        request_ids: Vec<String>,
        expires_at_unix_secs: u64,
    },
    Release {
        claim_id: String,
        released_at_unix_secs: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierCoverage {
    pub key_family: String,
    pub source: String,
    pub attempted: usize,
    pub supported: usize,
    pub conflicted: usize,
    pub unresolved: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierUnresolvedKey {
    pub frontier_id: String,
    pub namespace: String,
    pub value: String,
    pub surfaces: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierComponent {
    pub group_id: String,
    pub missing: String,
    pub settles_with: Vec<String>,
    pub items: usize,
    pub surfaces: Vec<String>,
    pub observation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierTerminal {
    pub reason: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierHistoryRequest {
    pub group_id: String,
    pub need: String,
    pub scope: BTreeMap<String, String>,
    pub before: Option<String>,
    pub settles_with: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierSeed {
    pub query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cluster_id: Option<String>,
    pub neighbourhood: Vec<String>,
    pub unresolved_keys: Vec<FrontierSeedKey>,
    pub unresolved_spellings: Vec<FrontierSeedSpelling>,
    pub unresolved_units: Vec<FrontierSeedUnit>,
    pub history_requests: Vec<FrontierHistoryRequest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierSeedKey {
    pub entity: String,
    pub namespace: String,
    pub settles_with: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierSeedSpelling {
    pub surface: String,
    pub group_id: String,
    pub settles_with: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FrontierSeedUnit {
    pub surface: String,
    pub settles_with: Vec<String>,
}

impl SessionFrontierOutput {
    /// `session next`: the same data, one plain line per fact. Every number and
    /// name printed here is a field of the JSON.
    pub fn render_summary(&self) -> String {
        let mut lines = vec![format!(
            "frontier solve_hash={} groups={}",
            self.solve_hash,
            self.components.len()
        )];
        if let Some(guide) = &self.guidance {
            lines.push(format!(
                "guidance {}",
                serde_json::to_string(guide).expect("guidance serializes")
            ));
        }
        if let Some(discovery) = &self.discovery {
            lines.push(format!(
                "discovery eligible_pairs={} shown={} omitted_pairs={}",
                discovery.eligible_pairs,
                discovery.candidates.len(),
                discovery.omitted_pairs
            ));
            for candidate in &discovery.candidates {
                lines.push(format!(
                    "candidate id={} left={} right={} missing={}",
                    candidate.frontier_id,
                    quoted(&candidate.surfaces[0]),
                    quoted(&candidate.surfaces[1]),
                    candidate.missing
                ));
            }
        }
        for group in &self.components {
            lines.push(format!(
                "group id={} items={} surfaces={} observations={} settles_with={}",
                group.group_id,
                group.items,
                group.surfaces.len(),
                group.observation_count,
                group.settles_with.join(",")
            ));
        }
        for item in &self.work_items {
            if let Some(requirements) = &item.requirements {
                lines.push(format!(
                    "requirements item={} rules_hash={} alternatives={}",
                    item.frontier_id,
                    self.rules_hash,
                    serde_json::to_string(&requirements.alternatives)
                        .expect("requirements serialize")
                ));
            }
        }
        for row in &self.coverage {
            lines.push(format!(
                "coverage key_family={} source={} attempted={} supported={} conflicted={} unresolved={}",
                row.key_family,
                quoted(&row.source),
                row.attempted,
                row.supported,
                row.conflicted,
                row.unresolved
            ));
        }
        for key in &self.unresolved_keys {
            lines.push(format!(
                "unresolved_key namespace={} value={} surfaces={}",
                key.namespace,
                quoted(&key.value),
                key.surfaces.len()
            ));
        }
        for row in &self.terminal {
            lines.push(format!(
                "terminal reason={} count={}",
                row.reason, row.count
            ));
        }
        for request in &self.history_requests {
            lines.push(history_line("history", request));
        }
        if let Some(seed) = &self.seed {
            lines.push(format!(
                "seed query={} neighbourhood={} unresolved_keys={} unresolved_spellings={} unresolved_units={} history_requests={}",
                quoted(&seed.query),
                seed.neighbourhood.len(),
                seed.unresolved_keys.len(),
                seed.unresolved_spellings.len(),
                seed.unresolved_units.len(),
                seed.history_requests.len()
            ));
            for key in &seed.unresolved_keys {
                lines.push(format!(
                    "seed_key entity={} namespace={}",
                    quoted(&key.entity),
                    key.namespace
                ));
            }
            for unit in &seed.unresolved_units {
                lines.push(format!("seed_unit surface={}", quoted(&unit.surface)));
            }
        }
        lines.join("\n")
    }
}

fn quoted(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn history_line(label: &str, request: &FrontierHistoryRequest) -> String {
    let scope = request
        .scope
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(";");
    format!(
        "{label} group={} need={} before={} scope={} settles_with={}",
        request.group_id,
        request.need,
        request.before.as_deref().unwrap_or("none"),
        quoted(&scope),
        request.settles_with.join(",")
    )
}

pub fn frontier(request: SessionFrontierRequest) -> Result<SessionFrontierOutput, Refusal> {
    frontier_partitioned(request, None, None)
}

pub fn guided_frontier(
    request: SessionFrontierRequest,
    shard: Option<FrontierShard>,
    limit: Option<usize>,
    path: &Path,
) -> Result<SessionFrontierOutput, Refusal> {
    let mut input = super::session_guidance::Input::read(path)?;
    if !input.provider_returns.is_empty() {
        return Err(explain_refusal(
            "Record provider returns through the active claim",
            json!({"writes_performed":false}),
            "Use canon session frontier record",
        ));
    }
    let session = absolute(&request.session)?;
    let mut output = frontier_partitioned(request, shard, None)?;
    let (solve, hash) = read_solve_hashed(&session)?;
    if hash != output.solve_hash {
        return Err(explain_refusal(
            "Solve changed during guidance",
            json!({"reason":"stale_solve"}),
            "Rerun frontier",
        ));
    }
    let now = unix_time_secs()?;
    let log = read_claim_log(&session)?;
    input.attempts.extend(
        log.events
            .iter()
            .flat_map(|event| match event {
                FrontierClaimEvent::Attempts { entries } => entries.as_slice(),
                _ => &[],
            })
            .cloned(),
    );
    input.validate_attempts()?;
    let leases = active_claims(&log.events, now)
        .into_values()
        .flat_map(|claim| claim.frontier_ids)
        .collect::<BTreeSet<_>>();
    let guidance = input.evaluate(&session, &solve, &output, &leases, now, limit)?;
    if read_solve_hashed(&session)?.1 != hash || !stale_reasons(&session, &solve)?.is_empty() {
        return Err(explain_refusal(
            "Inputs changed during guidance",
            json!({"reason":"stale_solve"}),
            "Rerun frontier",
        ));
    }
    output.guidance = Some(guidance);
    Ok(output)
}

pub fn frontier_partitioned(
    request: SessionFrontierRequest,
    shard: Option<FrontierShard>,
    limit: Option<usize>,
) -> Result<SessionFrontierOutput, Refusal> {
    let session = absolute(&request.session)?;
    let (solve, solve_hash) = read_solve_hashed(&session)?;
    let stale = stale_reasons(&session, &solve)?;
    if !stale.is_empty() {
        return Err(explain_refusal(
            "Session solve is stale; the frontier is bound to a current solve",
            json!({
                "reason": "stale_solve",
                "stale_reasons": stale,
                "writes_performed": false,
            }),
            "Run canon session solve, then rerun frontier",
        ));
    }
    let snapshot = open_stream(&session, SESSION_OBSERVATIONS_STREAM_ID)?;
    if request.include_candidates && snapshot.generation_id != solve.inputs.observations_generation
    {
        return Err(explain_refusal(
            "The observation generation changed while reading discovery candidates",
            json!({"reason": "stale_solve", "writes_performed": false}),
            "Run canon session solve, then rerun frontier",
        ));
    }
    let observations = read_observations(&snapshot)?;
    let mut output = build_frontier(
        &solve,
        &solve_hash,
        &observations,
        request.seed_entity.as_deref(),
        shard,
        limit,
    )?;
    if request.include_candidates {
        let remaining = limit.map(|limit| {
            limit.saturating_sub(output.work_items.len() + output.unresolved_keys.len())
        });
        output.discovery = Some(discovery_candidates(
            &session,
            &solve,
            &solve_hash,
            &observations,
            request.seed_entity.as_deref(),
            shard,
            remaining,
        )?);
    }
    Ok(output)
}

pub fn claim_frontier(
    request: SessionFrontierClaimRequest,
) -> Result<SessionFrontierClaimOutput, Refusal> {
    if request.worker.trim().is_empty() || request.worker.chars().count() > 128 {
        return Err(explain_refusal(
            "Frontier worker id must contain 1 to 128 characters",
            json!({"writes_performed": false}),
            "Pass a non-empty --worker id of at most 128 characters",
        ));
    }
    if request.limit == 0 || request.ttl_secs == 0 {
        return Err(explain_refusal(
            "Frontier claim limit and TTL must be positive",
            json!({"limit": request.limit, "ttl_secs": request.ttl_secs, "writes_performed": false}),
            "Pass --limit and --ttl-secs values greater than zero",
        ));
    }
    let session = absolute(&request.session)?;
    let frontier = frontier_partitioned(
        SessionFrontierRequest {
            session: session.clone(),
            seed_entity: None,
            include_candidates: request.include_candidates,
        },
        None,
        None,
    )?;
    let solve_hash = frontier.solve_hash.clone();
    let mut frontier_ids = frontier
        .work_items
        .iter()
        .map(|item| item.frontier_id.clone())
        .chain(
            frontier
                .unresolved_keys
                .iter()
                .map(|key| key.frontier_id.clone()),
        )
        .collect::<Vec<_>>();
    frontier_ids.sort();
    frontier_ids.dedup();
    if let Some(discovery) = &frontier.discovery {
        frontier_ids.extend(
            discovery
                .candidates
                .iter()
                .map(|row| row.frontier_id.clone()),
        );
    }

    for attempt in 0..SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS {
        let (current_solve, current_hash) = read_solve_hashed(&session)?;
        if current_hash != solve_hash || !stale_reasons(&session, &current_solve)?.is_empty() {
            return Err(explain_refusal(
                "Solve changed while claiming frontier work",
                json!({"reason":"stale_solve","writes_performed":false}),
                "Rerun frontier claim",
            ));
        }
        let now = unix_time_secs()?;
        let expires_at_unix_secs = now.checked_add(request.ttl_secs).ok_or_else(|| {
            explain_refusal(
                "Frontier claim TTL is too large",
                json!({"ttl_secs": request.ttl_secs, "writes_performed": false}),
                "Pass a smaller --ttl-secs value",
            )
        })?;
        let current = read_claim_log(&session)?;
        let active = active_claims(&current.events, now);
        // A frontier id hashes the item's content, so a lease keeps holding
        // when any worker solves again and the item is unchanged.
        let claimed_elsewhere = active
            .values()
            .flat_map(|claim| claim.frontier_ids.iter().cloned())
            .collect::<BTreeSet<_>>();
        let selected = frontier_ids
            .iter()
            .filter(|frontier_id| !claimed_elsewhere.contains(*frontier_id))
            .take(request.limit)
            .cloned()
            .collect::<Vec<_>>();
        if selected.is_empty() {
            return Ok(SessionFrontierClaimOutput {
                version: SESSION_FRONTIER_CLAIMS_VERSION.to_string(),
                solve_hash: solve_hash.clone(),
                claim_id: None,
                worker: request.worker,
                expires_at_unix_secs: None,
                frontier_ids: Vec::new(),
                work_items: Vec::new(),
                unresolved_keys: Vec::new(),
                candidates: request.include_candidates.then(Vec::new),
            });
        }
        let claim_material = serde_json::to_vec(&(
            "canon.entity.session.frontier.claim.v1",
            &request.worker,
            &solve_hash,
            &selected,
            expires_at_unix_secs,
            current.generation_id.as_deref(),
        ))
        .expect("claim identity fields serialize");
        let claim_id = format!("frontier-claim:{}", blake3::hash(&claim_material).to_hex());
        let request_ids = frontier
            .work_items
            .iter()
            .map(|item| (&item.frontier_id, &item.requests))
            .chain(
                frontier
                    .discovery
                    .iter()
                    .flat_map(|d| &d.candidates)
                    .map(|c| (&c.frontier_id, &c.requests)),
            )
            .filter(|(id, _)| selected.contains(id))
            .flat_map(|(_, requests)| requests.iter().map(|r| r.request_id.clone()))
            .collect::<BTreeSet<_>>();
        let event = FrontierClaimEvent::Claim {
            claim_id: claim_id.clone(),
            worker: request.worker.clone(),
            solve_hash: solve_hash.clone(),
            frontier_ids: selected.clone(),
            request_ids: request_ids.into_iter().collect(),
            expires_at_unix_secs,
        };
        match append_claim_event(&session, &current, &event) {
            Ok(()) => {
                let selected = selected.into_iter().collect::<BTreeSet<_>>();
                return Ok(SessionFrontierClaimOutput {
                    version: SESSION_FRONTIER_CLAIMS_VERSION.to_string(),
                    solve_hash,
                    claim_id: Some(claim_id),
                    worker: request.worker,
                    expires_at_unix_secs: Some(expires_at_unix_secs),
                    frontier_ids: selected.iter().cloned().collect(),
                    work_items: frontier
                        .work_items
                        .into_iter()
                        .filter(|item| selected.contains(&item.frontier_id))
                        .collect(),
                    unresolved_keys: frontier
                        .unresolved_keys
                        .into_iter()
                        .filter(|key| selected.contains(&key.frontier_id))
                        .collect(),
                    candidates: frontier.discovery.map(|discovery| {
                        discovery
                            .candidates
                            .into_iter()
                            .filter(|row| selected.contains(&row.frontier_id))
                            .collect()
                    }),
                });
            }
            Err(error) if error.is_stream_head_conflict() => {
                if attempt + 1 < SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS {
                    thread::sleep(frontier_claim_retry_delay(
                        &request.worker,
                        attempt,
                        current.generation_id.as_deref(),
                    ));
                }
            }
            Err(error) => {
                return Err(claim_publication_refusal(
                    error.message,
                    error.kind,
                    error.writes_performed,
                ));
            }
        }
    }

    Err(explain_refusal(
        "Frontier claim could not advance the session lease stream after bounded retries",
        json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "writes_performed": true}),
        "Retry the frontier claim after the concurrent claim writers finish",
    ))
}

/// Append a whole batch against the lease stream head. An identical retry
/// remains a no-op after expiry. A late result cannot release another lease.
pub fn record_attempts(session: &Path, guidance: &Path) -> Result<usize, Refusal> {
    let session = absolute(session)?;
    let input = super::session_guidance::Input::read(guidance)?;
    let reject = |message: &str| {
        explain_refusal(
            message,
            json!({"writes_performed":false}),
            "Check the claim, worker and request IDs",
        )
    };
    if input.attempts.is_empty() {
        return Err(reject("No acquisition attempts supplied"));
    }
    for retry in 0..SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS {
        let log = read_claim_log(&session)?;
        let active = active_claims(&log.events, unix_time_secs()?);
        let mut new = Vec::new();
        for attempt in &input.attempts {
            let prior = log
                .events
                .iter()
                .filter_map(|event| match event {
                    FrontierClaimEvent::Attempts { entries } => Some(entries),
                    _ => None,
                })
                .flatten()
                .find(|entry| entry.id == attempt.id);
            let mut bound = attempt.clone();
            if let Some(root) = input.provider_returns.get(&attempt.id) {
                let dir = guidance.parent().unwrap_or(Path::new(".")).join(root);
                bind_provider_return(&session, &input, &mut bound, &dir, prior)?;
            }
            if let Some(prior) = prior {
                if prior != &bound {
                    return Err(reject("Attempt ID already has a different result"));
                }
                continue;
            }
            let authorized = log.events.iter().any(|event| {
                matches!(event,
                FrontierClaimEvent::Claim { claim_id, worker, request_ids, .. }
                if attempt.claim_id.as_ref() == Some(claim_id)
                    && attempt.worker.as_ref() == Some(worker)
                    && active.contains_key(claim_id)
                    && request_ids.contains(&attempt.request_id))
            });
            if !authorized {
                return Err(reject("Attempt is outside the active worker claim"));
            }
            if let Some(projection) = &bound.projection {
                let claim_pinned = log.events.iter().any(|event|matches!(event,
                    FrontierClaimEvent::Claim {claim_id,solve_hash,..}
                    if bound.claim_id.as_ref()==Some(claim_id) && solve_hash==&projection.solve_hash));
                if !claim_pinned {
                    return Err(reject("Provider return superseded by a new solve"));
                }
            }
            new.push(bound);
        }
        let count = new.len();
        if count == 0 {
            return Ok(0);
        }
        match append_claim_event(
            &session,
            &log,
            &FrontierClaimEvent::Attempts { entries: new },
        ) {
            Ok(()) => return Ok(count),
            Err(error) if error.is_stream_head_conflict() => {
                thread::sleep(frontier_claim_retry_delay(
                    "record",
                    retry,
                    log.generation_id.as_deref(),
                ));
            }
            Err(error) => {
                return Err(claim_publication_refusal(
                    error.message,
                    error.kind,
                    error.writes_performed,
                ));
            }
        }
    }
    Err(reject("Concurrent updates prevented recording attempts"))
}

fn bind_provider_return(
    session: &Path,
    input: &super::session_guidance::Input,
    attempt: &mut super::session_guidance::Attempt,
    dir: &Path,
    prior: Option<&super::session_guidance::Attempt>,
) -> Result<(), Refusal> {
    use super::session_guidance::Projection;
    let reject = |message: &str| {
        explain_refusal(
            message,
            json!({"writes_performed":false}),
            "Verify the provider cut against the claimed request",
        )
    };
    let (request, solve_hash, surfaces) = if let Some(prior) = prior {
        let pin = prior
            .projection
            .as_ref()
            .ok_or_else(|| reject("Attempt already has a different result"))?;
        (
            pin.request.clone(),
            pin.solve_hash.clone(),
            pin.surfaces.clone(),
        )
    } else {
        let current = frontier(SessionFrontierRequest {
            session: session.to_owned(),
            seed_entity: None,
            include_candidates: true,
        })?;
        let request = current
            .work_items
            .iter()
            .flat_map(|item| &item.requests)
            .chain(
                current
                    .discovery
                    .iter()
                    .flat_map(|d| &d.candidates)
                    .flat_map(|item| &item.requests),
            )
            .find(|request| request.request_id == attempt.request_id)
            .ok_or_else(|| reject("Provider request is stale"))?;
        let snapshot = open_stream(session, SESSION_OBSERVATIONS_STREAM_ID)?;
        let rows = read_observations(&snapshot)?;
        let surface = |side: usize| {
            let mut names = rows
                .iter()
                .filter(|row| request.endpoints[side].contains(&row.obs_id))
                .map(|row| row.surface.clone())
                .collect::<BTreeSet<_>>();
            if names.len() != 1 {
                return Err(reject("Expected one surface per provider endpoint"));
            }
            Ok(names.pop_first().unwrap())
        };
        (
            request.clone(),
            current.solve_hash.clone(),
            [surface(0)?, surface(1)?],
        )
    };
    let (provider, origins) = input.provider(attempt, &request)?;
    let report = provider.verify_return(dir).map_err(reject)?;
    let rows = report["observations"]
        .as_array()
        .ok_or_else(|| reject("Missing observations"))?;
    let evidence = report["evidence"]
        .as_array()
        .ok_or_else(|| reject("Missing evidence"))?;
    let ([row], [claim]) = (rows.as_slice(), evidence.as_slice()) else {
        return Err(reject(
            "Provider return must contain a single admitted pair",
        ));
    };
    let id = row["obs_id"]
        .as_str()
        .ok_or_else(|| reject("Missing observation ID"))?;
    let left = claim["left"]
        .as_str()
        .ok_or_else(|| reject("Missing filing ID"))?;
    let side = request
        .endpoints
        .iter()
        .position(|ids| ids.iter().any(|s| s == left))
        .ok_or_else(|| reject("Unrelated filing"))?;
    if claim["right"] != id
        || claim["type"] != request.kind
        || row["surface"] != surfaces[1 - side]
        || row["entity_type"] != request.grain
        || row["context"] != json!(request.scope)
        || row["attrs"]["as_of"] != json!(request.before)
        || row["source"]["ancestry"]["origin_source_ids"] != json!(origins)
        || request.kind == "same_key"
            && !request
                .authoritative_keys
                .iter()
                .any(|key| row["keys"].get(key).is_some())
    {
        return Err(reject(
            "Provider return does not satisfy the requested scope, date, origin or pair",
        ));
    }
    let record =
        crate::session::preview_record(claim, &read_manifest(session)?.evidence_vocabulary_hash)
            .ok_or_else(|| reject("Invalid provider evidence"))?;
    let ids = vec![record.evidence_id];
    if !attempt.evidence_ids.is_empty() && attempt.evidence_ids != ids {
        return Err(reject("Provider evidence IDs differ"));
    }
    attempt.evidence_ids = ids;
    attempt.projection = Some(Projection {
        solve_hash,
        request,
        surfaces,
        observation_id: id.into(),
        report_blake3: crate::witness::hash_bytes(
            &serde_json::to_vec(&report).expect("report serializes"),
        ),
        withheld: report["matches"]
            .as_array()
            .map_or(0, |m| m.len().saturating_sub(1)),
    });
    Ok(())
}

pub fn release_frontier_claim(
    request: SessionFrontierReleaseRequest,
) -> Result<SessionFrontierReleaseOutput, Refusal> {
    let session = absolute(&request.session)?;
    open_stream(&session, SESSION_MANIFEST_STREAM_ID)?;
    for attempt in 0..SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS {
        let now = unix_time_secs()?;
        let current = read_claim_log(&session)?;
        let active = active_claims(&current.events, now);
        if !active.contains_key(&request.claim_id) {
            return Ok(SessionFrontierReleaseOutput {
                version: SESSION_FRONTIER_CLAIMS_VERSION.to_string(),
                claim_id: request.claim_id,
                released: false,
            });
        }
        let event = FrontierClaimEvent::Release {
            claim_id: request.claim_id.clone(),
            released_at_unix_secs: now,
        };
        match append_claim_event(&session, &current, &event) {
            Ok(()) => {
                return Ok(SessionFrontierReleaseOutput {
                    version: SESSION_FRONTIER_CLAIMS_VERSION.to_string(),
                    claim_id: request.claim_id,
                    released: true,
                });
            }
            Err(error) if error.is_stream_head_conflict() => {
                if attempt + 1 < SESSION_FRONTIER_CLAIMS_MAX_ATTEMPTS {
                    thread::sleep(frontier_claim_retry_delay(
                        &request.claim_id,
                        attempt,
                        current.generation_id.as_deref(),
                    ));
                }
            }
            Err(error) => {
                return Err(claim_publication_refusal(
                    error.message,
                    error.kind,
                    error.writes_performed,
                ));
            }
        }
    }
    Err(explain_refusal(
        "Frontier claim release could not advance the session lease stream after bounded retries",
        json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "writes_performed": true}),
        "Retry the release after the concurrent claim writers finish",
    ))
}

#[derive(Debug)]
struct ClaimLog {
    generation_id: Option<String>,
    events: Vec<FrontierClaimEvent>,
    next_sequence: u64,
}

#[derive(Debug)]
struct ActiveClaim {
    frontier_ids: Vec<String>,
    expires_at_unix_secs: u64,
}

fn read_claim_log(session: &Path) -> Result<ClaimLog, Refusal> {
    let snapshot = match open_current_stream_generation(session, SESSION_FRONTIER_CLAIMS_STREAM_ID)
    {
        Ok(snapshot) => Some(snapshot),
        Err(error) if error.kind == EntityPublicationErrorKind::UncommittedGeneration => None,
        Err(error) => {
            return Err(claim_publication_refusal(
                error.message,
                error.kind,
                error.writes_performed,
            ));
        }
    };
    let generation_id = snapshot
        .as_ref()
        .map(|snapshot| snapshot.generation_id.clone());
    let mut events = Vec::new();
    let mut next_sequence = 0u64;
    if let Some(snapshot) = snapshot.as_ref() {
        let records_prefix = format!("{SESSION_FRONTIER_CLAIMS_RECORDS_PATH}/");
        for logical_path in snapshot
            .logical_paths()
            .filter(|path| path.starts_with(records_prefix.as_str()))
        {
            let sequence = logical_path
                .strip_prefix(records_prefix.as_str())
                .and_then(|name| name.strip_suffix(".json"))
                .and_then(|sequence| sequence.parse::<u64>().ok())
                .ok_or_else(|| {
                    explain_refusal(
                        format!("Frontier claim record path is invalid: {logical_path}"),
                        json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "writes_performed": false}),
                        "Repair the session frontier claim stream before claiming more work",
                    )
                })?;
            if sequence != next_sequence {
                return Err(explain_refusal(
                    format!(
                        "Frontier claim stream sequence expected {next_sequence}, found {sequence}"
                    ),
                    json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "writes_performed": false}),
                    "Repair the session frontier claim stream before claiming more work",
                ));
            }
            let bytes = snapshot.read_logical_file(logical_path).ok_or_else(|| {
                explain_refusal(
                    format!("Frontier claim record {sequence} has no stored bytes"),
                    json!({
                        "stream": SESSION_FRONTIER_CLAIMS_STREAM_ID,
                        "logical_path": logical_path,
                        "writes_performed": false,
                    }),
                    "Repair the session frontier claim stream before claiming more work",
                )
            })?;
            let event = serde_json::from_slice(bytes).map_err(|error| {
                explain_refusal(
                    format!("Frontier claim record {sequence} is invalid: {error}"),
                    json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "sequence": sequence, "writes_performed": false}),
                    "Repair the session frontier claim log before claiming more work",
                )
            })?;
            events.push(event);
            next_sequence = next_sequence.checked_add(1).ok_or_else(|| {
                explain_refusal(
                    "Frontier claim stream sequence is exhausted",
                    json!({"stream": SESSION_FRONTIER_CLAIMS_STREAM_ID, "writes_performed": false}),
                    "Start a new session before adding more frontier claim records",
                )
            })?;
        }
    }
    Ok(ClaimLog {
        generation_id,
        events,
        next_sequence,
    })
}

fn active_claims(events: &[FrontierClaimEvent], now: u64) -> BTreeMap<String, ActiveClaim> {
    let mut claims = BTreeMap::new();
    for event in events {
        match event {
            FrontierClaimEvent::Attempts { .. } => {}
            FrontierClaimEvent::Claim {
                claim_id,
                frontier_ids,
                expires_at_unix_secs,
                ..
            } => {
                claims.insert(
                    claim_id.clone(),
                    ActiveClaim {
                        frontier_ids: frontier_ids.clone(),
                        expires_at_unix_secs: *expires_at_unix_secs,
                    },
                );
            }
            FrontierClaimEvent::Release { claim_id, .. } => {
                claims.remove(claim_id);
            }
        }
    }
    claims.retain(|_, claim: &mut ActiveClaim| claim.expires_at_unix_secs > now);
    claims
}

fn append_claim_event(
    session: &Path,
    current: &ClaimLog,
    event: &FrontierClaimEvent,
) -> Result<(), crate::entity::publication::EntityPublicationError> {
    let bytes = serde_json::to_vec(event).expect("claim events serialize");
    let logical_path = format!(
        "{SESSION_FRONTIER_CLAIMS_RECORDS_PATH}/{:020}.json",
        current.next_sequence
    );
    let upstream_artifacts = match event {
        FrontierClaimEvent::Claim { solve_hash, .. } => vec![EntityPublicationUpstreamRef {
            version: SESSION_SOLVE_STREAM_ID.to_string(),
            content_hash: solve_hash.clone(),
        }],
        FrontierClaimEvent::Release { .. } | FrontierClaimEvent::Attempts { .. } => Vec::new(),
    };
    let request = EntityPublicationRequest {
        stream_id: SESSION_FRONTIER_CLAIMS_STREAM_ID.to_string(),
        supersedes_generation_id: current.generation_id.clone(),
        request_fingerprint: format!(
            "blake3:{}",
            blake3::hash(SESSION_FRONTIER_CLAIMS_VERSION.as_bytes()).to_hex()
        ),
        cache_mode: "disabled".to_string(),
        cache_status: "cold_start".to_string(),
        cache_receipt_hash: format!(
            "blake3:{}",
            blake3::hash(b"canon.entity.session.frontier.claims.receipt.v1").to_hex()
        ),
        stage_order: vec!["session".to_string()],
        upstream_artifacts,
        files: vec![EntityPublicationFileInput::new(
            logical_path,
            "session",
            SESSION_FRONTIER_CLAIMS_VERSION,
            bytes,
        )],
        omit_logical_paths: Vec::new(),
    };
    // the record's number comes from the log just read, so the head must match it
    publish_stream_patch_at_head(session, request).map(|_| ())
}

fn frontier_claim_retry_delay(
    identity: &str,
    attempt: usize,
    generation_id: Option<&str>,
) -> Duration {
    const INITIAL_CAP_MILLIS: u64 = 24;
    const CAP_STEP_MILLIS: u64 = 4;
    const MAX_CAP_MILLIS: u64 = 100;

    let attempt = u64::try_from(attempt).unwrap_or(u64::MAX);
    let cap_millis = INITIAL_CAP_MILLIS
        .saturating_add(attempt.saturating_mul(CAP_STEP_MILLIS))
        .min(MAX_CAP_MILLIS);
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"canon.entity.session.frontier.claim-retry.v1\0");
    hasher.update(identity.as_bytes());
    hasher.update(&[0]);
    hasher.update(generation_id.unwrap_or("initial").as_bytes());
    hasher.update(&[0]);
    hasher.update(&attempt.to_le_bytes());
    let digest = hasher.finalize();
    let jitter = digest
        .as_bytes()
        .iter()
        .take(8)
        .enumerate()
        .fold(0_u64, |value, (index, byte)| {
            value | (u64::from(*byte) << (index * 8))
        });
    Duration::from_millis(1 + jitter % cap_millis)
}

fn unix_time_secs() -> Result<u64, Refusal> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|error| {
            explain_refusal(
                format!("System clock is before the Unix epoch: {error}"),
                json!({"writes_performed": false}),
                "Correct the system clock and retry the frontier lease operation",
            )
        })
}

fn claim_publication_refusal(
    message: String,
    kind: EntityPublicationErrorKind,
    writes_performed: bool,
) -> Refusal {
    explain_refusal(
        format!("Unable to update the session frontier claim stream: {message}"),
        json!({
            "stream": SESSION_FRONTIER_CLAIMS_STREAM_ID,
            "kind": format!("{kind:?}"),
            "writes_performed": writes_performed,
        }),
        "Repair the session publication and retry the frontier lease operation",
    )
}

fn absolute(path: &Path) -> Result<PathBuf, Refusal> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .map_err(|error| {
            explain_refusal(
                format!("Unable to resolve session path: {error}"),
                json!({"writes_performed": false}),
                "Pass an absolute session path",
            )
        })
}

/// One thing the frontier counts: a review pair, a contradiction or an
/// oversized cluster.
#[derive(Debug, Clone)]
struct Item {
    group_id: &'static str,
    surfaces: Vec<String>,
    settles_with: Vec<String>,
    identity_context: Vec<String>,
    /// Present for review pairs only.
    review: Option<ReviewFacts>,
    cannot_link_vetoes: Vec<FrontierCannotLinkVeto>,
}

#[derive(Debug, Clone)]
struct ReviewFacts {
    evidence_types: Vec<String>,
    requirements: Option<EvidenceRequirements>,
}

fn group_for_missing(missing: &str) -> &'static str {
    match missing {
        "second_lineage" => NEEDS_INDEPENDENT_ORIGIN,
        "second_evidence_type" => NEEDS_SECOND_EVIDENCE_TYPE,
        "required_evidence_type" => NEEDS_AUTHORITATIVE_KEY,
        _ => NEEDS_HUMAN,
    }
}

fn items_of(solve: &SessionSolveArtifact) -> Vec<Item> {
    let mut items = Vec::new();
    for review in &solve.review {
        let settles_with = review
            .requirements
            .as_ref()
            .map(EvidenceRequirements::needed_kinds)
            .unwrap_or_default();
        let group_id = match review.missing.as_str() {
            "required_evidence_type" if review.requirements.is_some() => {
                "needs_required_evidence_type"
            }
            missing => group_for_missing(missing),
        };
        items.push(Item {
            group_id,
            surfaces: vec![review.left_surface.clone(), review.right_surface.clone()],
            settles_with,
            identity_context: Vec::new(),
            review: Some(ReviewFacts {
                evidence_types: review.evidence_types.clone(),
                requirements: review.requirements.clone(),
            }),
            cannot_link_vetoes: Vec::new(),
        });
    }
    for contradiction in &solve.contradictions {
        items.push(Item {
            group_id: NEEDS_HUMAN,
            surfaces: contradiction.surfaces.clone(),
            settles_with: Vec::new(),
            identity_context: std::iter::once(format!("reason:{}", contradiction.reason))
                .chain(
                    contradiction
                        .obs_ids
                        .iter()
                        .map(|id| format!("observation:{id}")),
                )
                .chain(
                    contradiction
                        .evidence_ids
                        .iter()
                        .map(|id| format!("evidence:{id}")),
                )
                .collect(),
            review: None,
            cannot_link_vetoes: if matches!(
                contradiction.reason.as_str(),
                "distinct" | "registry_cannot_link"
            ) {
                vec![FrontierCannotLinkVeto {
                    reason: contradiction.reason.clone(),
                    evidence_ids: contradiction.evidence_ids.clone(),
                }]
            } else {
                Vec::new()
            },
        });
    }
    for cluster in solve
        .clusters
        .iter()
        .filter(|cluster| cluster.outcome == "oversized_cluster")
    {
        items.push(Item {
            group_id: NEEDS_HUMAN,
            surfaces: cluster.surfaces.clone(),
            settles_with: Vec::new(),
            identity_context: vec![format!("oversized_cluster:{}", cluster.cluster_id)],
            review: None,
            cannot_link_vetoes: Vec::new(),
        });
    }
    items
}

pub(crate) fn build_frontier(
    solve: &SessionSolveArtifact,
    solve_hash: &str,
    observations: &[ObservationView],
    seed_entity: Option<&str>,
    shard: Option<FrontierShard>,
    limit: Option<usize>,
) -> Result<SessionFrontierOutput, Refusal> {
    let seed = match seed_entity {
        Some(query) => Some(resolve_seed(solve, observations, query)?),
        None => None,
    };
    let scope = seed.as_ref().map(|seed| &seed.neighbourhood);
    let in_scope = |surfaces: &[String]| {
        scope.is_none_or(|scope| surfaces.iter().any(|surface| scope.contains(surface)))
    };

    let by_surface = surfaces_to_observations(observations);
    let mut items = items_of(solve)
        .into_iter()
        .filter(|item| in_scope(&item.surfaces))
        .collect::<Vec<_>>();

    let mut unresolved_keys = unresolved_keys_of(solve, observations, scope);
    let mut candidate_ids = items
        .iter()
        .map(item_frontier_id)
        .chain(unresolved_keys.iter().map(|key| key.frontier_id.clone()))
        .filter(|id| shard.is_none_or(|shard| id_in_shard(id, shard)))
        .collect::<Vec<_>>();
    candidate_ids.sort();
    candidate_ids.dedup();
    if let Some(limit) = limit {
        candidate_ids.truncate(limit);
    }
    let selected = candidate_ids.into_iter().collect::<BTreeSet<_>>();
    items.retain(|item| selected.contains(&item_frontier_id(item)));
    unresolved_keys.retain(|key| selected.contains(&key.frontier_id));

    let components = components_of(&items, &by_surface);
    let mut work_items = work_items_of(solve, &items, &by_surface);
    work_items.extend(key_work_items_of(solve, &unresolved_keys, &by_surface));
    work_items.sort_by(|left, right| left.frontier_id.cmp(&right.frontier_id));
    let history_requests = history_requests_of(&items, &by_surface);
    let coverage = coverage_of(solve, observations, scope);
    let terminal = terminal_of(solve, scope);

    let seed_block = seed.map(|seed| {
        seed_block_of(
            solve,
            observations,
            &items,
            &history_requests,
            seed,
            seed_entity.unwrap_or_default(),
        )
    });
    Ok(SessionFrontierOutput {
        guidance: None,
        rules_hash: solve.inputs.rules_hash.clone(),
        registry_snapshot: solve.inputs.registry.snapshot_hash.clone(),
        version: SESSION_FRONTIER_VERSION.to_string(),
        solve_hash: solve_hash.to_string(),
        coverage,
        unresolved_keys,
        components,
        work_items,
        discovery: None,
        terminal,
        history_requests,
        seed: seed_block,
        partition: shard.map(|shard| FrontierPartition {
            index: shard.index,
            total: shard.total,
            limit,
        }),
    })
}

const FRONTIER_MAX_OBSERVATIONS_PER_ITEM: usize = 32;
const FRONTIER_MAX_LINEAGES_PER_OBSERVATION: usize = 16;
const FRONTIER_MAX_KEY_FAMILIES_PER_OBSERVATION: usize = 32;
const FRONTIER_MAX_KEY_VALUES_PER_FAMILY: usize = 16;

fn item_frontier_id(item: &Item) -> String {
    let mut surfaces = item.surfaces.clone();
    surfaces.sort();
    surfaces.dedup();
    let mut settles_with = item.settles_with.clone();
    settles_with.sort();
    settles_with.dedup();
    let mut evidence_types = item
        .review
        .as_ref()
        .map(|review| review.evidence_types.clone())
        .unwrap_or_default();
    evidence_types.sort();
    evidence_types.dedup();
    let mut vetoes = item.cannot_link_vetoes.clone();
    vetoes.sort();
    vetoes.dedup();
    let mut identity_context = item.identity_context.clone();
    if let Some(r) = item.review.as_ref().and_then(|r| r.requirements.as_ref())
        && !r.endpoints.iter().all(Vec::is_empty)
    {
        identity_context.push(
            serde_json::to_string(&(&r.endpoints, &r.incumbents)).expect("endpoints serialize"),
        );
    }
    identity_context.sort();
    identity_context.dedup();
    let material = serde_json::to_vec(&(
        "canon.entity.session.frontier.item.v1",
        item.group_id,
        surfaces,
        settles_with,
        evidence_types,
        vetoes,
        identity_context,
    ))
    .expect("frontier identity fields serialize");
    format!("frontier:{}", blake3::hash(&material).to_hex())
}

const MAX_DISCOVERY_CANDIDATES: usize = 100;

fn discovery_candidates(
    session: &Path,
    solve: &SessionSolveArtifact,
    solve_hash: &str,
    observations: &[ObservationView],
    seed_entity: Option<&str>,
    shard: Option<FrontierShard>,
    limit: Option<usize>,
) -> Result<FrontierDiscovery, Refusal> {
    let empty = FrontierDiscovery {
        eligible_pairs: 0,
        omitted_pairs: 0,
        candidates: Vec::new(),
    };
    let published = open_stream(session, SESSION_SOLVE_STREAM_ID)?;
    if published
        .read_logical_file("solve/solve.json")
        .map(crate::witness::hash_bytes)
        .as_deref()
        != Some(solve_hash)
    {
        return Err(explain_refusal(
            "The solve changed while reading discovery candidates",
            json!({"reason": "stale_solve", "writes_performed": false}),
            "Rerun frontier",
        ));
    }
    let Some(ids) = published.read_logical_file(DISCOVERY_ELIGIBILITY_PATH) else {
        return Ok(empty);
    };
    let ids: BTreeSet<String> = serde_json::from_slice(ids).map_err(|error| {
        explain_refusal(
            format!("Unable to read discovery evidence IDs: {error}"),
            json!({"writes_performed": false}),
            "Run canon session solve, then rerun frontier",
        )
    })?;
    if ids.is_empty() {
        return Ok(empty);
    }
    let records = if let Some(generation) = &solve.inputs.evidence_generation {
        let snapshot = open_stream(session, SESSION_EVIDENCE_STREAM_ID)?;
        if &snapshot.generation_id != generation {
            return Err(explain_refusal(
                "The evidence generation changed while reading discovery candidates",
                json!({"reason": "stale_solve", "writes_performed": false}),
                "Run canon session solve, then rerun frontier",
            ));
        }
        read_evidence_as(&snapshot, |record| {
            ids.contains(&record.evidence_id).then_some(record)
        })?
    } else {
        Vec::new()
    };
    let seed = seed_entity
        .map(|query| resolve_seed(solve, observations, query))
        .transpose()?;
    let by_id: BTreeMap<_, _> = observations
        .iter()
        .map(|row| (row.obs_id.as_str(), row))
        .collect();
    let ordered = |left: &str, right: &str| {
        if left <= right {
            [left.to_string(), right.to_string()]
        } else {
            [right.to_string(), left.to_string()]
        }
    };
    let mut pairs: BTreeMap<_, FrontierCandidate> = BTreeMap::new();
    let rules = if super::session::retained_policy_matches(&published, solve) {
        let path = "solve/rules.yaml";
        published
            .read_logical_file(path)
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .and_then(|text| {
                super::session::rules::parse_rules_text(std::path::Path::new(path), text).ok()
            })
    } else {
        None
    };
    let mut observed_pairs = BTreeSet::new();
    let graph_records = solve.derived_evidence.iter().filter(|record| {
        record.operator.operator_id == "relationship_candidate" && ids.contains(&record.evidence_id)
    });
    for (from_graph, record) in records
        .into_iter()
        .flatten()
        .map(|record| (false, record))
        .chain(graph_records.cloned().map(|record| (true, record)))
    {
        let EvidenceTarget::Pair { left_id, right_id } = &record.target else {
            continue;
        };
        let endpoints = ordered(left_id, right_id);
        let [Some(left), Some(right)] = endpoints
            .each_ref()
            .map(|id| by_id.get(id.as_str()).copied())
        else {
            continue;
        };
        let surfaces = [left.surface.clone(), right.surface.clone()];
        if seed.as_ref().is_some_and(|seed| {
            !surfaces
                .iter()
                .any(|surface| seed.neighbourhood.contains(surface))
        }) {
            continue;
        }
        let id_material = serde_json::to_vec(&("canon.session.discovery.pair.v1", &endpoints))
            .expect("candidate identity serializes");
        let frontier_id = format!("frontier:{}", blake3::hash(&id_material).to_hex());
        if shard.is_some_and(|shard| !id_in_shard(&frontier_id, shard)) {
            continue;
        }
        let basis = extension_value(&record, "basis");
        let score_units = basis
            .as_ref()
            .and_then(|basis| basis.get("score_units"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|score| u32::try_from(score).ok())
            .filter(|score| crate::entity::score::ScoreUnits::from_scaled(*score).is_some());
        let candidate = FrontierCandidate {
            requests: rules
                .as_ref()
                .map(|(rules, _)| {
                    let requirement = EvidenceRequirements::for_candidate(rules, &endpoints);
                    let mut scoped = BTreeMap::<&str, Vec<&ObservationView>>::new();
                    for row in [left, right] {
                        scoped.entry(row.surface.as_str()).or_default().push(row);
                    }
                    super::session_guidance::requests(solve, &requirement, &scoped)
                })
                .unwrap_or_default(),
            frontier_id,
            endpoints: endpoints.clone(),
            surfaces,
            evidence_id: record.evidence_id,
            score_units,
            basis,
            provenance: record.provenance,
            missing: "needs_independent_corroboration",
        };
        if !from_graph {
            observed_pairs.insert(endpoints.clone());
        }
        if from_graph
            || pairs
                .get(&endpoints)
                .is_none_or(|existing| existing.score_units < candidate.score_units)
        {
            pairs.insert(endpoints, candidate);
        }
    }
    let mut candidates: Vec<_> = pairs.into_values().collect();
    candidates.sort_by(|left, right| {
        right
            .score_units
            .cmp(&left.score_units)
            .then_with(|| left.endpoints.cmp(&right.endpoints))
    });
    let eligible_pairs = candidates.len();
    let cap = limit
        .unwrap_or(MAX_DISCOVERY_CANDIDATES)
        .min(MAX_DISCOVERY_CANDIDATES);
    let candidates = if let Some(graph) = &solve.relationship_discovery {
        let reserved = diversify_candidates(
            candidates
                .iter()
                .filter(|candidate| !observed_pairs.contains(&candidate.endpoints))
                .cloned()
                .collect(),
            graph.review_slots.min(cap),
        );
        let reserved_ids = reserved
            .iter()
            .map(|candidate| candidate.frontier_id.as_str())
            .collect::<BTreeSet<_>>();
        let remaining = diversify_candidates(
            candidates
                .into_iter()
                .filter(|candidate| !reserved_ids.contains(candidate.frontier_id.as_str()))
                .collect(),
            cap - reserved.len(),
        );
        reserved.into_iter().chain(remaining).collect()
    } else {
        diversify_candidates(candidates, cap)
    };
    Ok(FrontierDiscovery {
        eligible_pairs,
        omitted_pairs: eligible_pairs - candidates.len(),
        candidates,
    })
}

fn diversify_candidates(candidates: Vec<FrontierCandidate>, cap: usize) -> Vec<FrontierCandidate> {
    let mut families = crate::entity::solve::SurfaceUnionFind::default();
    for candidate in &candidates {
        families.union(&candidate.endpoints[0], &candidate.endpoints[1]);
    }
    let mut family_counts = BTreeMap::<String, usize>::new();
    // Keep only the first cap entries ordered by their rank in the family and
    // the original score order, so a large family cannot consume the first page.
    let mut selected = BTreeMap::new();
    for (rank, candidate) in candidates.into_iter().enumerate() {
        let position = family_counts
            .entry(families.find(&candidate.endpoints[0]))
            .or_default();
        selected.insert((*position, rank), candidate);
        *position += 1;
        if selected.len() > cap {
            selected.pop_last();
        }
    }
    selected.into_values().collect()
}

fn id_in_shard(id: &str, shard: FrontierShard) -> bool {
    let Some(digest) = id.strip_prefix("frontier:") else {
        return false;
    };
    let Some(prefix_hex) = digest.get(..16) else {
        return false;
    };
    let Ok(prefix) = u64::from_str_radix(prefix_hex, 16) else {
        return false;
    };
    prefix % shard.total == shard.index
}

fn work_items_of(
    solve: &SessionSolveArtifact,
    items: &[Item],
    by_surface: &BTreeMap<&str, Vec<&ObservationView>>,
) -> Vec<FrontierWorkItem> {
    let mut work_items = items
        .iter()
        .map(|item| {
            let mut surfaces = item.surfaces.clone();
            surfaces.sort();
            surfaces.dedup();
            let requirements = item.review.as_ref().and_then(|r| r.requirements.as_ref());
            let scoped = requirements
                .filter(|r| !r.endpoints.iter().all(Vec::is_empty))
                .map(|r| {
                    let ids: BTreeSet<_> = r.endpoints.iter().flatten().collect();
                    surfaces
                        .iter()
                        .map(|surface| {
                            let rows = by_surface
                                .get(surface.as_str())
                                .into_iter()
                                .flatten()
                                .filter(|row| ids.contains(&row.obs_id))
                                .copied()
                                .collect();
                            (surface.as_str(), rows)
                        })
                        .collect::<BTreeMap<_, _>>()
                });
            let rows = scoped.as_ref().unwrap_or(by_surface);
            let (observations, observations_truncated) = observations_for_surfaces(&surfaces, rows);
            let mut incumbent_candidates = solve
                .clusters
                .iter()
                .filter(|cluster| {
                    cluster
                        .surfaces
                        .iter()
                        .any(|surface| surfaces.binary_search(surface).is_ok())
                })
                .filter_map(|cluster| cluster.incumbent_canonical_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            incumbent_candidates.sort();
            if let Some(r) = requirements.filter(|_| scoped.is_some()) {
                incumbent_candidates = r.incumbents.iter().flatten().cloned().collect();
                incumbent_candidates.sort();
                incumbent_candidates.dedup();
            }
            let existing_partial_evidence = item
                .review
                .as_ref()
                .map(|review| review.evidence_types.clone())
                .unwrap_or_default();
            let mut needed_evidence_kinds = item.settles_with.clone();
            needed_evidence_kinds.sort();
            needed_evidence_kinds.dedup();
            FrontierWorkItem {
                requests: requirements
                    .map(|r| super::session_guidance::requests(solve, r, rows))
                    .unwrap_or_default(),
                frontier_id: item_frontier_id(item),
                missing: item.group_id.to_string(),
                surfaces,
                observations,
                observations_truncated,
                incumbent_candidates,
                existing_partial_evidence,
                cannot_link_vetoes: item.cannot_link_vetoes.clone(),
                needed_evidence_kinds,
                requirements: item.review.as_ref().and_then(|r| r.requirements.clone()),
                hard_stop: if item.review.is_none() {
                    item.identity_context.first().cloned()
                } else {
                    None
                },
            }
        })
        .collect::<Vec<_>>();
    work_items.sort_by(|left, right| left.frontier_id.cmp(&right.frontier_id));
    work_items
}

fn key_work_items_of(
    solve: &SessionSolveArtifact,
    keys: &[FrontierUnresolvedKey],
    by_surface: &BTreeMap<&str, Vec<&ObservationView>>,
) -> Vec<FrontierWorkItem> {
    keys.iter()
        .map(|key| {
            let (observations, observations_truncated) =
                observations_for_surfaces(&key.surfaces, by_surface);
            let incumbent_candidates = solve
                .clusters
                .iter()
                .filter(|cluster| {
                    cluster
                        .surfaces
                        .iter()
                        .any(|surface| key.surfaces.contains(surface))
                })
                .filter_map(|cluster| cluster.incumbent_canonical_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let cannot_link_vetoes = solve
                .contradictions
                .iter()
                .filter(|contradiction| {
                    matches!(
                        contradiction.reason.as_str(),
                        "distinct" | "registry_cannot_link"
                    ) && contradiction
                        .surfaces
                        .iter()
                        .any(|surface| key.surfaces.contains(surface))
                })
                .map(|contradiction| FrontierCannotLinkVeto {
                    reason: contradiction.reason.clone(),
                    evidence_ids: contradiction.evidence_ids.clone(),
                })
                .collect();
            FrontierWorkItem {
                frontier_id: key.frontier_id.clone(),
                missing: NEEDS_AUTHORITATIVE_KEY.to_string(),
                surfaces: key.surfaces.clone(),
                observations,
                observations_truncated,
                incumbent_candidates,
                existing_partial_evidence: Vec::new(),
                cannot_link_vetoes,
                needed_evidence_kinds: vec![key.namespace.clone()],
                requests: Vec::new(),
                requirements: None,
                hard_stop: None,
            }
        })
        .collect()
}

fn observations_for_surfaces(
    surfaces: &[String],
    by_surface: &BTreeMap<&str, Vec<&ObservationView>>,
) -> (Vec<FrontierObservation>, bool) {
    let mut details_truncated = false;
    let mut observations = surfaces
        .iter()
        .flat_map(|surface| by_surface.get(surface.as_str()).into_iter().flatten())
        .map(|observation| {
            let lineages = observation
                .lineages
                .iter()
                .take(FRONTIER_MAX_LINEAGES_PER_OBSERVATION)
                .cloned()
                .collect::<Vec<_>>();
            let mut truncated = observation.lineages.len() > lineages.len();
            let keys = observation
                .keys
                .iter()
                .take(FRONTIER_MAX_KEY_FAMILIES_PER_OBSERVATION)
                .map(|(namespace, observed_values)| {
                    let values = observed_values
                        .iter()
                        .take(FRONTIER_MAX_KEY_VALUES_PER_FAMILY)
                        .cloned()
                        .collect::<Vec<_>>();
                    truncated |= observed_values.len() > values.len();
                    (namespace.clone(), values)
                })
                .collect::<BTreeMap<_, _>>();
            truncated |= observation.keys.len() > keys.len();
            details_truncated |= truncated;
            FrontierObservation {
                obs_id: observation.obs_id.clone(),
                surface: observation.surface.clone(),
                lineages,
                keys,
                details_truncated: truncated,
            }
        })
        .collect::<Vec<_>>();
    observations
        .sort_by(|left, right| (&left.surface, &left.obs_id).cmp(&(&right.surface, &right.obs_id)));
    observations
        .dedup_by(|left, right| left.surface == right.surface && left.obs_id == right.obs_id);
    let truncated = observations.len() > FRONTIER_MAX_OBSERVATIONS_PER_ITEM || details_truncated;
    observations.truncate(FRONTIER_MAX_OBSERVATIONS_PER_ITEM);
    (observations, truncated)
}

fn surfaces_to_observations(
    observations: &[ObservationView],
) -> BTreeMap<&str, Vec<&ObservationView>> {
    let mut by_surface = BTreeMap::<&str, Vec<&ObservationView>>::new();
    for observation in observations {
        by_surface
            .entry(observation.surface.as_str())
            .or_default()
            .push(observation);
    }
    by_surface
}

fn components_of(
    items: &[Item],
    by_surface: &BTreeMap<&str, Vec<&ObservationView>>,
) -> Vec<FrontierComponent> {
    let mut groups = BTreeMap::<&'static str, Vec<&Item>>::new();
    for item in items {
        groups.entry(item.group_id).or_default().push(item);
    }
    groups
        .into_iter()
        .map(|(group_id, group)| {
            let surfaces = group
                .iter()
                .flat_map(|item| item.surfaces.iter().cloned())
                .collect::<BTreeSet<_>>();
            let settles_with = group
                .iter()
                .flat_map(|item| item.settles_with.iter().cloned())
                .collect::<BTreeSet<_>>();
            let observation_count = surfaces
                .iter()
                .map(|surface| by_surface.get(surface.as_str()).map_or(0, Vec::len))
                .sum();
            FrontierComponent {
                group_id: group_id.to_string(),
                missing: group_id.to_string(),
                settles_with: settles_with.into_iter().collect(),
                items: group.len(),
                surfaces: surfaces.into_iter().collect(),
                observation_count,
            }
        })
        .collect()
}

/// A history request for each review pair that `same_slot` could settle: the
/// context the pair's observations share names the scope, and the earliest
/// as-of date among them is the `before` bound.
fn history_requests_of(
    items: &[Item],
    by_surface: &BTreeMap<&str, Vec<&ObservationView>>,
) -> Vec<FrontierHistoryRequest> {
    let mut requests = BTreeSet::<(String, BTreeMap<String, String>, Option<String>)>::new();
    for item in items {
        let Some(review) = &item.review else {
            continue;
        };
        if review.evidence_types.iter().any(|kind| kind == "same_slot")
            || !item.settles_with.iter().any(|kind| kind == "same_slot")
        {
            continue;
        }
        let observations = item
            .surfaces
            .iter()
            .flat_map(|surface| by_surface.get(surface.as_str()).into_iter().flatten())
            .copied()
            .filter(|row| {
                !row.restricted
                    && review.requirements.as_ref().is_none_or(|r| {
                        r.endpoints.iter().all(Vec::is_empty)
                            || r.endpoints.iter().flatten().any(|id| id == &row.obs_id)
                    })
            })
            .collect::<Vec<_>>();
        let Some(scope) = shared_scope(&observations) else {
            continue;
        };
        let before = observations
            .iter()
            .filter_map(|observation| observation.as_of.clone())
            .min();
        requests.insert((item.group_id.to_string(), scope, before));
    }
    requests
        .into_iter()
        .map(|(group_id, scope, before)| FrontierHistoryRequest {
            group_id,
            need: "prior_observations".to_string(),
            scope,
            before,
            settles_with: vec!["same_slot".to_string()],
        })
        .collect()
}

/// Context entries every observation carries with the same value, leaving out
/// the as-of dates. `None` when nothing is shared.
fn shared_scope(observations: &[&ObservationView]) -> Option<BTreeMap<String, String>> {
    let mut iter = observations.iter();
    let first = iter.next()?;
    let mut scope = first
        .context
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "as_of" | "as_of_date"))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    for observation in iter {
        scope.retain(|name, value| observation.context.get(name) == Some(value));
    }
    (!scope.is_empty()).then_some(scope)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SurfaceState {
    Supported,
    Conflicted,
    Unresolved,
}

fn surface_states(solve: &SessionSolveArtifact) -> BTreeMap<String, SurfaceState> {
    let mut states = BTreeMap::new();
    for cluster in &solve.clusters {
        let state = match cluster.outcome.as_str() {
            "accepted" | "resolved_existing" => SurfaceState::Supported,
            "contradiction" => SurfaceState::Conflicted,
            _ => SurfaceState::Unresolved,
        };
        for surface in &cluster.surfaces {
            states.insert(surface.clone(), state);
        }
    }
    for contradiction in &solve.contradictions {
        for surface in &contradiction.surfaces {
            states.insert(surface.clone(), SurfaceState::Conflicted);
        }
    }
    states
}

fn sources_of(observation: &ObservationView) -> Vec<String> {
    if observation.lineages.is_empty() {
        vec![UNKNOWN_SOURCE.to_string()]
    } else {
        observation.lineages.iter().cloned().collect()
    }
}

fn coverage_of(
    solve: &SessionSolveArtifact,
    observations: &[ObservationView],
    scope: Option<&BTreeSet<String>>,
) -> Vec<FrontierCoverage> {
    let states = surface_states(solve);
    let mut attempted = BTreeMap::<(String, String), BTreeSet<String>>::new();
    for observation in observations {
        if scope.is_some_and(|scope| !scope.contains(&observation.surface)) {
            continue;
        }
        let families = observation
            .keys
            .keys()
            .cloned()
            .chain(std::iter::once("name".to_string()))
            .collect::<BTreeSet<_>>();
        for source in sources_of(observation) {
            for family in &families {
                attempted
                    .entry((family.clone(), source.clone()))
                    .or_default()
                    .insert(observation.surface.clone());
            }
        }
    }
    attempted
        .into_iter()
        .map(|((key_family, source), surfaces)| {
            let count = |wanted: SurfaceState| {
                surfaces
                    .iter()
                    .filter(|surface| {
                        states
                            .get(*surface)
                            .copied()
                            .unwrap_or(SurfaceState::Unresolved)
                            == wanted
                    })
                    .count()
            };
            FrontierCoverage {
                key_family,
                source,
                attempted: surfaces.len(),
                supported: count(SurfaceState::Supported),
                conflicted: count(SurfaceState::Conflicted),
                unresolved: count(SurfaceState::Unresolved),
            }
        })
        .collect()
}

fn has_partner(cluster: Option<&SessionSolveCluster>) -> bool {
    cluster.is_some_and(|cluster| {
        cluster.surfaces.len() > 1 || cluster.incumbent_canonical_id.is_some()
    })
}

fn unresolved_keys_of(
    solve: &SessionSolveArtifact,
    observations: &[ObservationView],
    scope: Option<&BTreeSet<String>>,
) -> Vec<FrontierUnresolvedKey> {
    let cluster_of = |surface: &str| {
        solve
            .clusters
            .iter()
            .find(|cluster| cluster.surfaces.iter().any(|member| member == surface))
    };
    let contradicted = solve
        .contradictions
        .iter()
        .flat_map(|contradiction| contradiction.surfaces.iter().cloned())
        .collect::<BTreeSet<_>>();
    let mut values = BTreeMap::<(String, String), (BTreeSet<String>, BTreeSet<String>)>::new();
    for observation in observations {
        for namespace in &solve.authoritative_keys {
            for value in observation.keys.get(namespace).into_iter().flatten() {
                // A reviewer already decided what this value cannot settle.
                if solve
                    .ambiguous_keys
                    .iter()
                    .any(|held| held.namespace == *namespace && held.value == *value)
                {
                    continue;
                }
                let entry = values
                    .entry((namespace.clone(), value.clone()))
                    .or_default();
                entry.0.insert(observation.surface.clone());
                entry.1.extend(sources_of(observation));
            }
        }
    }
    values
        .into_iter()
        .filter(|(_, (surfaces, _))| {
            let alone = surfaces.len() == 1
                && surfaces
                    .iter()
                    .all(|surface| !has_partner(cluster_of(surface)));
            let conflicting = surfaces
                .iter()
                .any(|surface| contradicted.contains(surface));
            (alone || conflicting)
                && scope.is_none_or(|scope| surfaces.iter().any(|surface| scope.contains(surface)))
        })
        .map(|((namespace, value), (surfaces, sources))| {
            let material =
                serde_json::to_vec(&("canon.entity.session.frontier.key.v1", &namespace, &value))
                    .expect("key serializes");
            FrontierUnresolvedKey {
                frontier_id: format!("frontier:{}", blake3::hash(&material).to_hex()),
                namespace,
                value,
                surfaces: surfaces.into_iter().collect(),
                sources: sources.into_iter().collect(),
            }
        })
        .collect()
}

fn terminal_of(
    solve: &SessionSolveArtifact,
    scope: Option<&BTreeSet<String>>,
) -> Vec<FrontierTerminal> {
    let in_review_or_contradiction = solve
        .review
        .iter()
        .flat_map(|review| [review.left_surface.clone(), review.right_surface.clone()])
        .chain(
            solve
                .contradictions
                .iter()
                .flat_map(|contradiction| contradiction.surfaces.iter().cloned()),
        )
        .collect::<BTreeSet<_>>();
    let standalone = solve
        .clusters
        .iter()
        .filter(|cluster| cluster.outcome == "standalone")
        .filter(|cluster| {
            cluster
                .surfaces
                .iter()
                .all(|surface| !in_review_or_contradiction.contains(surface))
        })
        .filter(|cluster| {
            scope.is_none_or(|scope| {
                cluster
                    .surfaces
                    .iter()
                    .any(|surface| scope.contains(surface))
            })
        })
        .count();
    let mut rows = Vec::new();
    if scope.is_none() && solve.dangling_evidence_count > 0 {
        rows.push(FrontierTerminal {
            reason: "dangling_evidence".to_string(),
            count: solve.dangling_evidence_count,
        });
    }
    if standalone > 0 {
        rows.push(FrontierTerminal {
            reason: "standalone_no_positive_evidence".to_string(),
            count: standalone,
        });
    }
    rows.sort_by(|left, right| left.reason.cmp(&right.reason));
    rows
}

struct ResolvedSeed {
    canonical_id: Option<String>,
    cluster_id: Option<String>,
    cluster_surfaces: BTreeSet<String>,
    linked: BTreeSet<String>,
    units: BTreeSet<String>,
    /// Surfaces linked by `part_of` evidence or detected as units.
    neighbourhood: BTreeSet<String>,
    part_of_linked: BTreeSet<String>,
}

fn resolve_seed(
    solve: &SessionSolveArtifact,
    observations: &[ObservationView],
    query: &str,
) -> Result<ResolvedSeed, Refusal> {
    let clusters = solve
        .clusters
        .iter()
        .filter(|cluster| {
            cluster.incumbent_canonical_id.as_deref() == Some(query)
                || cluster.surfaces.iter().any(|surface| surface == query)
        })
        .collect::<Vec<_>>();
    let mut cluster_surfaces = clusters
        .iter()
        .flat_map(|cluster| cluster.surfaces.iter().cloned())
        .collect::<BTreeSet<_>>();
    if cluster_surfaces.is_empty()
        && observations
            .iter()
            .any(|observation| observation.surface == query)
    {
        cluster_surfaces.insert(query.to_string());
    }
    if cluster_surfaces.is_empty() {
        return Err(explain_refusal(
            format!("Frontier seed entity '{query}' was not found"),
            json!({"seed_entity": query, "writes_performed": false}),
            "Run canon session status for the session state, then rerun frontier",
        ));
    }
    let mut linked = BTreeSet::new();
    for relation in solve.relations.iter().filter(|r| r.relation == "part_of") {
        let ends = [
            &relation.left_surface,
            &relation.right_surface,
            &relation.subject_surface,
            &relation.object_surface,
        ];
        if ends.iter().any(|end| cluster_surfaces.contains(*end)) {
            linked.extend(
                ends.iter()
                    .filter(|end| !end.is_empty() && !cluster_surfaces.contains(**end))
                    .map(|end| (*end).clone()),
            );
        }
    }
    let incumbent = clusters
        .iter()
        .find_map(|cluster| cluster.incumbent_canonical_id.clone());
    // A unit looks like one when its observations carry a role and either name
    // the seed in their context or start with the seed's surface.
    let mut units = BTreeSet::new();
    for observation in observations {
        if cluster_surfaces.contains(&observation.surface)
            || linked.contains(&observation.surface)
            || !observation.context.contains_key("role")
        {
            continue;
        }
        let names_seed = observation.context.values().any(|value| {
            cluster_surfaces.contains(value)
                || value == query
                || incumbent.as_deref() == Some(value.as_str())
        });
        let prefixed = cluster_surfaces.iter().any(|surface| {
            observation
                .surface
                .strip_prefix(surface.as_str())
                .is_some_and(|rest| rest.starts_with(' '))
        });
        if names_seed || prefixed {
            units.insert(observation.surface.clone());
        }
    }
    let neighbourhood = cluster_surfaces
        .iter()
        .chain(linked.iter())
        .chain(units.iter())
        .cloned()
        .collect::<BTreeSet<_>>();
    Ok(ResolvedSeed {
        canonical_id: incumbent,
        cluster_id: clusters.first().map(|cluster| cluster.cluster_id.clone()),
        cluster_surfaces,
        part_of_linked: linked.clone(),
        linked,
        units,
        neighbourhood,
    })
}

fn seed_block_of(
    solve: &SessionSolveArtifact,
    observations: &[ObservationView],
    items: &[Item],
    history_requests: &[FrontierHistoryRequest],
    seed: ResolvedSeed,
    query: &str,
) -> FrontierSeed {
    let keys_of = |surfaces: &BTreeSet<String>| {
        let mut present = BTreeSet::new();
        for observation in observations
            .iter()
            .filter(|observation| surfaces.contains(&observation.surface))
        {
            present.extend(observation.keys.keys().cloned());
        }
        for cluster in solve.clusters.iter().filter(|cluster| {
            cluster
                .surfaces
                .iter()
                .any(|surface| surfaces.contains(surface))
        }) {
            present.extend(cluster.keys.keys().cloned());
        }
        present
    };
    let mut entities = vec![(query.to_string(), seed.cluster_surfaces.clone())];
    for surface in seed.linked.iter().chain(seed.units.iter()) {
        entities.push((surface.clone(), BTreeSet::from([surface.clone()])));
    }
    let mut unresolved_keys = Vec::new();
    for (entity, surfaces) in &entities {
        let present = keys_of(surfaces);
        for namespace in &solve.authoritative_keys {
            if !present.contains(namespace) {
                unresolved_keys.push(FrontierSeedKey {
                    entity: entity.clone(),
                    namespace: namespace.clone(),
                    settles_with: vec!["same_key".to_string()],
                });
            }
        }
    }
    let mut spellings = BTreeMap::<String, (String, Vec<String>)>::new();
    for item in items.iter().filter(|item| item.review.is_some()) {
        for surface in &item.surfaces {
            spellings
                .entry(surface.clone())
                .or_insert_with(|| (item.group_id.to_string(), item.settles_with.clone()));
        }
    }
    let unresolved_spellings = spellings
        .into_iter()
        .map(|(surface, (group_id, settles_with))| FrontierSeedSpelling {
            surface,
            group_id,
            settles_with,
        })
        .collect();
    let unresolved_units = seed
        .units
        .iter()
        .filter(|surface| !seed.part_of_linked.contains(*surface))
        .map(|surface| FrontierSeedUnit {
            surface: surface.clone(),
            settles_with: vec!["part_of".to_string()],
        })
        .collect();
    FrontierSeed {
        query: query.to_string(),
        canonical_id: seed.canonical_id,
        cluster_id: seed.cluster_id,
        neighbourhood: seed.neighbourhood.into_iter().collect(),
        unresolved_keys,
        unresolved_spellings,
        unresolved_units,
        history_requests: history_requests.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::session::{
        SessionSolveContradiction, SessionSolveInputs, SessionSolveRegistry, SessionSolveReview,
    };

    fn solve(
        review: Vec<SessionSolveReview>,
        contradictions: Vec<SessionSolveContradiction>,
        clusters: Vec<SessionSolveCluster>,
    ) -> SessionSolveArtifact {
        SessionSolveArtifact {
            version: "v1".to_string(),
            inputs: SessionSolveInputs {
                observations_generation: "o".to_string(),
                evidence_generation: None,
                rules_hash: "r".to_string(),
                registry: SessionSolveRegistry {
                    id: "registry".to_string(),
                    version: "0.1.0".to_string(),
                    snapshot_hash: "s".to_string(),
                    escrow_snapshot_hash: String::new(),
                },
            },
            authoritative_keys: vec!["cik".to_string()],
            commit_key_namespaces: Vec::new(),
            summary: Default::default(),
            clusters,
            review,
            relations: Vec::new(),
            suppressed_relation_evidence_ids: Default::default(),
            contradictions,
            standalone_count: 0,
            dangling_evidence_count: 0,
            derived_evidence: Vec::new(),
            relationship_discovery: None,
            scoped_aliases: Vec::new(),
            units: Vec::new(),
            shared_names: Vec::new(),
            ambiguous_keys: Vec::new(),
            key_pairings: Default::default(),
        }
    }

    fn review(left: &str, right: &str, types: &[&str], missing: &str) -> SessionSolveReview {
        SessionSolveReview {
            requirements: if missing == "required_evidence_type" {
                None
            } else {
                Some(EvidenceRequirements {
                    endpoints: Default::default(),
                    incumbents: Default::default(),
                    support: Vec::new(),
                    eligible_types: ["name_equivalent", "same_slot", "attribute_agreement"]
                        .map(String::from)
                        .to_vec(),
                    credited_types: types.iter().map(|kind| kind.to_string()).collect(),
                    origin_components: BTreeSet::new(),
                    alternatives: vec![crate::entity::session::Alternative {
                        missing_required: vec![],
                        additional_types: 2usize.saturating_sub(types.len()),
                        additional_origins: usize::from(missing == "second_lineage"),
                        possible: true,
                    }],
                    trade_name_only: false,
                    hard_stop: None,
                })
            },
            left_surface: left.to_string(),
            right_surface: right.to_string(),
            evidence_types: types.iter().map(|kind| (*kind).to_string()).collect(),
            lineage_count: 1,
            missing: missing.to_string(),
            known_pending: false,
            escrow_id: None,
        }
    }

    fn cluster(id: &str, outcome: &str, surfaces: &[&str]) -> SessionSolveCluster {
        SessionSolveCluster {
            cluster_id: id.to_string(),
            outcome: outcome.to_string(),
            tier: None,
            surfaces: surfaces
                .iter()
                .map(|surface| (*surface).to_string())
                .collect(),
            observation_count: surfaces.len(),
            keys: BTreeMap::new(),
            incumbent_canonical_id: None,
            accepting_evidence_ids: Vec::new(),
            reason: String::new(),
            conflict_reasons: Vec::new(),
        }
    }

    fn observation(id: &str, surface: &str, lineage: &str, cik: Option<&str>) -> ObservationView {
        ObservationView {
            grain: "organisation".to_string(),
            restricted: false,
            obs_id: id.to_string(),
            surface: surface.to_string(),
            lineages: BTreeSet::from([lineage.to_string()]),
            keys: cik
                .map(|value| {
                    BTreeMap::from([("cik".to_string(), BTreeSet::from([value.to_string()]))])
                })
                .unwrap_or_default(),
            context: BTreeMap::new(),
            as_of: None,
        }
    }

    #[test]
    fn groups_split_by_missing_condition_with_their_settles_with() {
        let mut reviews = Vec::new();
        for index in 0..20 {
            reviews.push(review(
                &format!("o{index}a"),
                &format!("o{index}b"),
                &["name_equivalent", "same_slot"],
                "second_lineage",
            ));
        }
        for index in 0..7 {
            reviews.push(review(
                &format!("t{index}a"),
                &format!("t{index}b"),
                &["name_equivalent"],
                "second_evidence_type",
            ));
        }
        let contradictions = (0..3)
            .map(|index| SessionSolveContradiction {
                reason: "distinct".to_string(),
                surfaces: vec![format!("c{index}a"), format!("c{index}b")],
                obs_ids: Vec::new(),
                evidence_ids: Vec::new(),
            })
            .collect();
        let artifact = solve(reviews, contradictions, Vec::new());
        let frontier = build_frontier(&artifact, "h", &[], None, None, None).unwrap();
        let groups = frontier
            .components
            .iter()
            .map(|group| (group.group_id.as_str(), group))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups["needs_independent_origin"].items, 20);
        assert_eq!(
            groups["needs_independent_origin"].settles_with,
            ["attribute_agreement", "name_equivalent", "same_slot"]
        );
        assert_eq!(groups["needs_second_evidence_type"].items, 7);
        assert_eq!(
            groups["needs_second_evidence_type"].settles_with,
            ["attribute_agreement", "same_slot"],
            "the type already present settles nothing new"
        );
        assert_eq!(groups["needs_human"].items, 3);
        assert!(groups["needs_human"].settles_with.is_empty());
        // Deterministic order: by group id.
        let ids = frontier
            .components
            .iter()
            .map(|group| group.group_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                "needs_human",
                "needs_independent_origin",
                "needs_second_evidence_type"
            ]
        );
    }

    #[test]
    fn legacy_review_without_policy_does_not_invent_a_key_request() {
        let artifact = solve(
            vec![review(
                "a",
                "b",
                &["name_equivalent"],
                "required_evidence_type",
            )],
            Vec::new(),
            Vec::new(),
        );
        let frontier = build_frontier(&artifact, "h", &[], None, None, None).unwrap();
        assert_eq!(frontier.components[0].group_id, "needs_authoritative_key");
        assert!(frontier.components[0].settles_with.is_empty());
    }

    #[test]
    fn shards_are_a_complete_disjoint_partition_and_tasks_carry_bounded_evidence() {
        let reviews = (0..80)
            .map(|index| {
                review(
                    &format!("pair-{index:03}-left"),
                    &format!("pair-{index:03}-right"),
                    &["name_equivalent"],
                    "second_evidence_type",
                )
            })
            .collect();
        let mut incumbent = cluster("incumbent", "accepted", &["pair-000-left"]);
        incumbent.incumbent_canonical_id = Some("ORG-001".to_string());
        let artifact = solve(
            reviews,
            vec![SessionSolveContradiction {
                reason: "distinct".to_string(),
                surfaces: vec!["veto-left".to_string(), "veto-right".to_string()],
                obs_ids: vec!["veto-proof".to_string()],
                evidence_ids: vec!["evidence-veto".to_string()],
            }],
            vec![incumbent],
        );
        let mut observations = (0..160)
            .map(|index| {
                let pair = index / 2;
                let side = if index % 2 == 0 { "left" } else { "right" };
                observation(
                    &format!("obs-{index:03}"),
                    &format!("pair-{pair:03}-{side}"),
                    "source-a",
                    Some(&format!("key-{index:03}")),
                )
            })
            .collect::<Vec<_>>();
        observations.push(observation("veto-obs", "veto-left", "source-v", None));
        observations.push(observation("veto-obs2", "veto-right", "source-v", None));
        let full = build_frontier(&artifact, "solve", &observations, None, None, None).unwrap();
        assert_eq!(
            full.work_items
                .iter()
                .map(|item| item.frontier_id.as_str())
                .collect::<BTreeSet<_>>()
                .len(),
            240
        );
        let review_task = full
            .work_items
            .iter()
            .find(|item| item.surfaces.contains(&"pair-000-left".to_string()))
            .unwrap();
        assert_eq!(review_task.existing_partial_evidence, ["name_equivalent"]);
        assert_eq!(
            review_task.needed_evidence_kinds,
            ["attribute_agreement", "same_slot"]
        );
        assert_eq!(review_task.incumbent_candidates, ["ORG-001"]);
        assert_eq!(review_task.observations.len(), 2);
        assert_eq!(review_task.observations[0].obs_id, "obs-000");
        let veto = full
            .work_items
            .iter()
            .find(|item| item.surfaces.contains(&"veto-left".to_string()))
            .unwrap();
        assert_eq!(veto.cannot_link_vetoes.len(), 1);
        assert_eq!(veto.cannot_link_vetoes[0].reason, "distinct");
        assert_eq!(veto.cannot_link_vetoes[0].evidence_ids, ["evidence-veto"]);
        let key_task = full
            .work_items
            .iter()
            .find(|item| item.missing == NEEDS_AUTHORITATIVE_KEY)
            .unwrap();
        assert_eq!(key_task.needed_evidence_kinds, ["cik"]);
        assert_eq!(key_task.observations.len(), 1);

        let mut union = BTreeSet::new();
        for index in 0..4 {
            let shard = build_frontier(
                &artifact,
                "solve",
                &observations,
                None,
                Some(FrontierShard { index, total: 4 }),
                None,
            )
            .unwrap();
            let local = shard
                .work_items
                .iter()
                .map(|item| item.frontier_id.clone())
                .chain(
                    shard
                        .unresolved_keys
                        .iter()
                        .map(|key| key.frontier_id.clone()),
                )
                .collect::<BTreeSet<_>>();
            assert!(
                local.into_iter().all(|id| union.insert(id)),
                "shard {index} overlaps"
            );
        }
        let expected = full
            .work_items
            .iter()
            .map(|item| item.frontier_id.clone())
            .chain(
                full.unresolved_keys
                    .iter()
                    .map(|key| key.frontier_id.clone()),
            )
            .collect::<BTreeSet<_>>();
        assert_eq!(union, expected);

        let limited =
            build_frontier(&artifact, "solve", &observations, None, None, Some(7)).unwrap();
        let limited_ids = limited
            .work_items
            .iter()
            .map(|item| item.frontier_id.clone())
            .chain(
                limited
                    .unresolved_keys
                    .iter()
                    .map(|key| key.frontier_id.clone()),
            )
            .collect::<BTreeSet<_>>();
        assert_eq!(limited_ids.len(), 7);
    }

    #[test]
    fn work_item_observations_are_capped_with_an_explicit_truncation_marker() {
        let artifact = solve(
            vec![review(
                "shared-left",
                "shared-right",
                &["same_slot"],
                "second_lineage",
            )],
            Vec::new(),
            Vec::new(),
        );
        let observations = (0..40)
            .map(|index| {
                observation(
                    &format!("obs-{index:02}"),
                    if index % 2 == 0 {
                        "shared-left"
                    } else {
                        "shared-right"
                    },
                    "source",
                    None,
                )
            })
            .collect::<Vec<_>>();
        let frontier = build_frontier(&artifact, "solve", &observations, None, None, None).unwrap();
        assert_eq!(frontier.work_items.len(), 1);
        assert_eq!(
            frontier.work_items[0].observations.len(),
            FRONTIER_MAX_OBSERVATIONS_PER_ITEM
        );
        assert!(frontier.work_items[0].observations_truncated);
    }

    #[test]
    fn shard_syntax_rejects_empty_and_out_of_range_partitions() {
        assert_eq!(
            FrontierShard::parse("0/4"),
            Ok(FrontierShard { index: 0, total: 4 })
        );
        for invalid in ["0", "1/0", "4/4", "x/2", "0/x"] {
            assert!(FrontierShard::parse(invalid).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn distinct_contradictions_on_the_same_surfaces_keep_distinct_frontier_ids() {
        let frontier = build_frontier(
            &solve(
                Vec::new(),
                vec![
                    SessionSolveContradiction {
                        reason: "key_conflict".to_string(),
                        surfaces: vec!["same-left".to_string(), "same-right".to_string()],
                        obs_ids: vec!["obs-a".to_string()],
                        evidence_ids: vec!["evidence-a".to_string()],
                    },
                    SessionSolveContradiction {
                        reason: "temporal_conflict".to_string(),
                        surfaces: vec!["same-left".to_string(), "same-right".to_string()],
                        obs_ids: vec!["obs-b".to_string()],
                        evidence_ids: vec!["evidence-b".to_string()],
                    },
                ],
                Vec::new(),
            ),
            "solve",
            &[],
            None,
            None,
            None,
        )
        .unwrap();

        assert_eq!(frontier.work_items.len(), 2);
        assert_ne!(
            frontier.work_items[0].frontier_id,
            frontier.work_items[1].frontier_id
        );
    }

    #[test]
    fn lease_events_release_items_and_expire_without_mutating_the_log() {
        let events = vec![
            FrontierClaimEvent::Claim {
                claim_id: "live".to_string(),
                worker: "worker-a".to_string(),
                solve_hash: "solve-current".to_string(),
                frontier_ids: vec!["frontier:a".to_string()],
                request_ids: Vec::new(),
                expires_at_unix_secs: 200,
            },
            FrontierClaimEvent::Claim {
                claim_id: "expired".to_string(),
                worker: "worker-b".to_string(),
                solve_hash: "solve-current".to_string(),
                frontier_ids: vec!["frontier:b".to_string()],
                request_ids: Vec::new(),
                expires_at_unix_secs: 100,
            },
            FrontierClaimEvent::Claim {
                claim_id: "released".to_string(),
                worker: "worker-c".to_string(),
                solve_hash: "solve-current".to_string(),
                frontier_ids: vec!["frontier:c".to_string()],
                request_ids: Vec::new(),
                expires_at_unix_secs: 200,
            },
            FrontierClaimEvent::Release {
                claim_id: "released".to_string(),
                released_at_unix_secs: 150,
            },
        ];
        let active = active_claims(&events, 150);
        assert_eq!(active.len(), 1);
        assert_eq!(active["live"].frontier_ids, ["frontier:a"]);
        assert!(!active.contains_key("expired"));
        assert!(!active.contains_key("released"));
        assert_eq!(
            events.len(),
            4,
            "expiry and release do not rewrite prior events"
        );
    }

    #[test]
    fn coverage_counts_distinct_surfaces_per_family_and_source() {
        let artifact = solve(
            Vec::new(),
            vec![SessionSolveContradiction {
                reason: "key_conflict".to_string(),
                surfaces: vec!["Gamma".to_string()],
                obs_ids: Vec::new(),
                evidence_ids: Vec::new(),
            }],
            vec![
                cluster("c1", "accepted", &["Alpha", "Alpha Inc"]),
                cluster("c2", "standalone", &["Beta"]),
                cluster("c3", "contradiction", &["Gamma"]),
            ],
        );
        let observations = vec![
            observation("1", "Alpha", "s1", Some("1")),
            observation("2", "Alpha", "s1", Some("1")),
            observation("3", "Alpha Inc", "s1", Some("1")),
            observation("4", "Beta", "s1", Some("2")),
            observation("5", "Gamma", "s1", Some("3")),
            observation("6", "Beta", "s2", None),
        ];
        let frontier = build_frontier(&artifact, "h", &observations, None, None, None).unwrap();
        let cik = frontier
            .coverage
            .iter()
            .find(|row| row.key_family == "cik" && row.source == "s1")
            .unwrap();
        assert_eq!(
            (cik.attempted, cik.supported, cik.conflicted, cik.unresolved),
            (4, 2, 1, 1),
            "two rows on Alpha are one surface"
        );
        let name = frontier
            .coverage
            .iter()
            .find(|row| row.key_family == "name" && row.source == "s2")
            .unwrap();
        assert_eq!((name.attempted, name.supported, name.unresolved), (1, 0, 1));
        // Beta's key sits on one surface with no partner; Gamma's is in a
        // contradiction; Alpha's key has partners and is not listed.
        let listed = frontier
            .unresolved_keys
            .iter()
            .map(|key| key.value.as_str())
            .collect::<Vec<_>>();
        assert_eq!(listed, ["2", "3"]);
    }

    #[test]
    fn history_request_takes_shared_context_and_the_earliest_date() {
        let artifact = solve(
            vec![review(
                "A",
                "B",
                &["name_equivalent"],
                "second_evidence_type",
            )],
            Vec::new(),
            Vec::new(),
        );
        let mut left = observation("1", "A", "s1", None);
        left.context = BTreeMap::from([
            ("deal".to_string(), "D".to_string()),
            ("loan".to_string(), "L".to_string()),
            ("role".to_string(), "sponsor".to_string()),
            ("as_of_date".to_string(), "2025-03-31".to_string()),
        ]);
        left.as_of = Some("2025-03-31".to_string());
        let mut right = observation("2", "B", "s2", None);
        right.context = BTreeMap::from([
            ("deal".to_string(), "D".to_string()),
            ("loan".to_string(), "L".to_string()),
            ("role".to_string(), "sponsor".to_string()),
            ("trustee".to_string(), "other".to_string()),
        ]);
        right.as_of = Some("2025-06-30".to_string());
        let frontier = build_frontier(&artifact, "h", &[left, right], None, None, None).unwrap();
        assert_eq!(frontier.history_requests.len(), 1);
        let request = &frontier.history_requests[0];
        assert_eq!(request.need, "prior_observations");
        assert_eq!(
            request.scope,
            BTreeMap::from([
                ("deal".to_string(), "D".to_string()),
                ("loan".to_string(), "L".to_string()),
                ("role".to_string(), "sponsor".to_string()),
            ])
        );
        assert_eq!(request.before.as_deref(), Some("2025-03-31"));
        assert_eq!(request.settles_with, ["same_slot"]);

        // A pair that already has same_slot needs no history.
        let artifact = solve(
            vec![review(
                "A",
                "B",
                &["same_slot", "name_equivalent"],
                "second_lineage",
            )],
            Vec::new(),
            Vec::new(),
        );
        assert!(
            build_frontier(&artifact, "h", &[], None, None, None)
                .unwrap()
                .history_requests
                .is_empty()
        );
    }

    #[test]
    fn no_field_is_named_how_command_or_recipe() {
        let artifact = solve(
            vec![review("A", "B", &["name_equivalent"], "second_lineage")],
            Vec::new(),
            vec![cluster("c", "standalone", &["A"])],
        );
        let frontier = build_frontier(&artifact, "h", &[], None, None, None).unwrap();
        let text = serde_json::to_string(&frontier).unwrap();
        for forbidden in ["\"how\"", "\"command\"", "\"recipe\"", "next_command"] {
            assert!(!text.contains(forbidden), "{forbidden} in {text}");
        }
    }
}
