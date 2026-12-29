//! Requests describe missing facts for an external driver. Only the solver
//! can decide whether returned evidence changes an identity.
use super::{
    session::{EvidenceRequirements, SessionSolveArtifact},
    session_explain::ObservationView,
};
use super::{session_explain::explain_refusal, session_frontier::SessionFrontierOutput};
use crate::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRequest {
    pub request_id: String,
    pub kind: String,
    pub grain: String,
    pub endpoints: [Vec<String>; 2],
    pub incumbents: [Option<String>; 2],
    pub scope: BTreeMap<String, String>,
    pub before: Option<String>,
    pub rules_hash: String,
    pub registry_snapshot: String,
    pub independent_origin_needed: bool,
    pub authoritative_keys: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    version: String,
    #[serde(default)]
    capabilities: Option<Vec<Capability>>,
    #[serde(default)]
    budget: Option<Budget>,
    #[serde(default)]
    pub(crate) attempts: Vec<Attempt>,
    #[serde(default)]
    pub(crate) provider_returns: BTreeMap<String, std::path::PathBuf>,
    #[serde(default)]
    scenarios: Vec<Scenario>,
    #[serde(default)]
    unranked: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Capability {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    origin_ids: BTreeSet<String>,
    kind: String,
    grain: String,
    authority: String,
    #[serde(default)]
    scope: BTreeMap<String, String>,
    from: Option<String>,
    through: Option<String>,
    #[serde(default)]
    restrictions: Vec<String>,
    unavailable: Option<String>,
    unit: String,
    cost: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    unit: String,
    total: u64,
    reviews: usize,
    work: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Attempt {
    pub(crate) id: String,
    pub(crate) request_id: String,
    pub(crate) worker: Option<String>,
    pub(crate) claim_id: Option<String>,
    capability_id: String,
    unit: String,
    spent: Option<u64>,
    status: AttemptStatus,
    #[serde(default)]
    pub(crate) evidence_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) projection: Option<Projection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Projection {
    pub(crate) solve_hash: String,
    pub(crate) report_blake3: String,
    pub(crate) request: EvidenceRequest,
    pub(crate) surfaces: [String; 2],
    pub(crate) observation_id: String,
    pub(crate) withheld: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AttemptStatus {
    Failed,
    Unavailable,
    Returned,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    request_id: String,
    #[serde(default)]
    with_requests: Vec<String>,
    outcome: String,
    authority: String,
    as_of: String,
    independent: bool,
    #[serde(default)]
    facts: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Guidance {
    inventory_hash: Option<String>,
    lease_time: u64,
    items: usize,
    requests: usize,
    omitted: usize,
    partial: bool,
    remaining: Option<u64>,
    reviews_remaining: Option<usize>,
    work: usize,
    reasons: BTreeSet<String>,
    ranked: Vec<Action>,
    plan: Vec<Choice>,
    attempts: Vec<Attempt>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    provider_results: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Action {
    request: EvidenceRequest,
    items: BTreeSet<String>,
    options: Vec<OptionMatch>,
    effects: Vec<Value>,
    affected: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    requires: BTreeSet<String>,
    discrimination: String,
    reasons: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Choice {
    request_id: String,
    capability_id: String,
    cost: u64,
    reviews: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct OptionMatch {
    id: String,
    cost: Option<u64>,
    unit: String,
    restrictions: Vec<String>,
    exclusions: Vec<String>,
}

fn invalid(message: &str) -> Refusal {
    explain_refusal(
        message,
        json!({"reason":"invalid_guidance","writes_performed":false}),
        "Check the guidance input and rerun frontier",
    )
}

fn date(value: &str) -> bool {
    chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok()
}

impl Capability {
    fn matches(&self, request: &EvidenceRequest) -> OptionMatch {
        let mut exclusions = Vec::new();
        if self.grain != request.grain || self.kind != request.kind {
            exclusions.push("kind_or_grain".into());
        }
        if self.authority != "sourced" {
            exclusions.push("authority".into());
        }
        if self
            .scope
            .iter()
            .any(|(key, value)| request.scope.get(key) != Some(value))
        {
            exclusions.push("scope".into());
        }
        if (self.from.is_some() || self.through.is_some())
            && request.before.as_ref().is_none_or(|day| {
                !date(day)
                    || self.from.as_ref().is_some_and(|from| day < from)
                    || self.through.as_ref().is_some_and(|through| day > through)
            })
        {
            exclusions.push("date".into());
        }
        if let Some(reason) = &self.unavailable {
            exclusions.push(reason.clone());
        }
        if !self.restrictions.is_empty() {
            exclusions.push("restricted".into());
        }
        OptionMatch {
            id: self.id.clone(),
            cost: self.cost,
            unit: self.unit.clone(),
            restrictions: self.restrictions.clone(),
            exclusions,
        }
    }
}

impl Input {
    pub(crate) fn read(path: &Path) -> Result<Self, Refusal> {
        let bytes = std::fs::read(path).map_err(|_| invalid("Cannot read guidance input"))?;
        let mut input: Self =
            serde_json::from_slice(&bytes).map_err(|_| invalid("Invalid guidance JSON"))?;
        if input.version != "canon.session.guidance.v1" {
            return Err(invalid("Unsupported guidance version"));
        }
        if let Some(options) = input.capabilities.as_mut() {
            options.sort_by(|a, b| a.id.cmp(&b.id));
            if options.windows(2).any(|w| w[0].id == w[1].id)
                || options.iter().any(|c| {
                    [&c.id, &c.kind, &c.grain, &c.authority, &c.unit]
                        .iter()
                        .any(|s| s.trim().is_empty())
                        || c.from.iter().chain(&c.through).any(|s| !date(s))
                        || matches!((&c.from, &c.through), (Some(a),Some(b)) if a > b)
                        || c.provider.as_ref().is_some_and(|name| {
                            c.origin_ids.is_empty()
                                || c.origin_ids.iter().any(|id| id.trim().is_empty())
                                || c.scope.is_empty()
                                || c.from.is_none()
                                || c.through.is_none()
                                || crate::registry::find_provider(name)
                                    .is_none_or(|p| !p.supports_evidence(&c.grain, &c.kind))
                        })
                })
            {
                return Err(invalid("Invalid or duplicate capability"));
            }
        }
        if input
            .budget
            .as_ref()
            .is_some_and(|b| b.unit.trim().is_empty())
        {
            return Err(invalid("Budget requires a cost unit"));
        }
        if input.attempts.iter().any(|a| a.projection.is_some())
            || input.provider_returns.keys().any(|id| {
                !input
                    .attempts
                    .iter()
                    .any(|a| &a.id == id && a.status == AttemptStatus::Returned)
            })
        {
            return Err(invalid("Invalid provider return binding"));
        }
        input.validate_attempts()?;
        input
            .scenarios
            .sort_by(|a, b| (&a.request_id, &a.outcome).cmp(&(&b.request_id, &b.outcome)));
        Ok(input)
    }

    pub(crate) fn validate_attempts(&mut self) -> Result<(), Refusal> {
        self.attempts.sort_by(|a, b| a.id.cmp(&b.id));
        self.attempts.dedup();
        if self.attempts.windows(2).any(|w| w[0].id == w[1].id)
            || self.attempts.iter().any(|a| {
                a.id.is_empty()
                    || a.request_id.is_empty()
                    || a.capability_id.is_empty()
                    || a.unit.is_empty()
                    || (a.status == AttemptStatus::Returned)
                        != (!a.evidence_ids.is_empty() || self.provider_returns.contains_key(&a.id))
            })
        {
            return Err(invalid("Invalid or conflicting attempt"));
        }
        Ok(())
    }

    pub(crate) fn provider(
        &self,
        attempt: &Attempt,
        request: &EvidenceRequest,
    ) -> Result<(crate::registry::Provider, &BTreeSet<String>), Refusal> {
        let cap = self
            .capabilities
            .as_ref()
            .and_then(|options| options.iter().find(|c| c.id == attempt.capability_id))
            .filter(|c| {
                c.scope == request.scope
                    && c.unit == attempt.unit
                    && c.matches(request).exclusions.is_empty()
            })
            .ok_or_else(|| invalid("Provider return outside declared capability"))?;
        let provider = cap
            .provider
            .as_deref()
            .and_then(crate::registry::find_provider)
            .ok_or_else(|| invalid("Missing provider declaration"))?;
        Ok((provider, &cap.origin_ids))
    }

    pub(crate) fn evaluate(
        self,
        session: &Path,
        solve: &SessionSolveArtifact,
        frontier: &SessionFrontierOutput,
        leases: &BTreeSet<String>,
        now: u64,
        limit: Option<usize>,
    ) -> Result<Guidance, Refusal> {
        let mut actions = BTreeMap::new();
        let mut reasons = BTreeSet::new();
        for item in &frontier.work_items {
            if item.hard_stop.is_some() {
                reasons.insert("human_review".into());
            } else if item.requests.is_empty() {
                reasons.insert("no_eligible_action".into());
            }
        }
        let candidates = frontier
            .discovery
            .iter()
            .flat_map(|discovery| &discovery.candidates);
        let items = frontier
            .work_items
            .iter()
            .map(|item| (&item.frontier_id, &item.requests))
            .chain(candidates.map(|candidate| (&candidate.frontier_id, &candidate.requests)));
        for (item_id, requests) in items {
            for request in requests {
                let action = actions
                    .entry(&request.request_id)
                    .or_insert_with(|| Action {
                        request: request.clone(),
                        items: BTreeSet::new(),
                        options: Vec::new(),
                        effects: Vec::new(),
                        affected: BTreeSet::new(),
                        requires: BTreeSet::new(),
                        discrimination: "unknown".into(),
                        reasons: BTreeSet::new(),
                    });
                action.items.insert(item_id.clone());
                if leases.contains(item_id) {
                    action.reasons.insert("pending_worker".into());
                }
            }
        }
        let mut remaining = self.budget.as_ref().map(|b| b.total);
        let mut reviews_remaining = self.budget.as_ref().map(|b| b.reviews);
        let mut work = 0;
        let mut partial = false;
        let cap = self.budget.as_ref().map_or(0, |b| b.work);
        for attempt in &self.attempts {
            if let Some(budget) = &self.budget
                && attempt.unit == budget.unit
            {
                remaining = match (remaining, attempt.spent) {
                    (Some(balance), Some(cost)) => Some(
                        balance
                            .checked_sub(cost)
                            .ok_or_else(|| invalid("Spend exceeds total budget"))?,
                    ),
                    _ => None,
                };
            }
            if let Some(action) = actions.get_mut(&attempt.request_id) {
                let reason = match attempt.status {
                    AttemptStatus::Failed => "failed_attempt",
                    AttemptStatus::Unavailable => "unavailable",
                    AttemptStatus::Returned => {
                        let recorded = solve
                            .review
                            .iter()
                            .filter_map(|review| review.requirements.as_ref())
                            .filter(|r| {
                                let mut endpoints = r.endpoints.clone();
                                endpoints.sort();
                                endpoints == action.request.endpoints
                            })
                            .flat_map(|r| r.support.iter())
                            .map(|s| &s.evidence_id)
                            .collect::<BTreeSet<_>>();
                        if attempt.evidence_ids.iter().all(|id| recorded.contains(id)) {
                            "returned_insufficient"
                        } else {
                            "unverified_return"
                        }
                    }
                };
                action.reasons.insert(reason.into());
            }
        }
        let scopes = actions
            .iter()
            .map(|(key, action)| (*key, action.request.endpoints.clone()))
            .collect::<BTreeMap<_, _>>();
        for action in actions.values_mut() {
            if let Some(options) = &self.capabilities {
                action.options = options.iter().map(|c| c.matches(&action.request)).collect();
                if action.options.iter().all(|o| !o.exclusions.is_empty()) {
                    action.reasons.insert("unavailable".into());
                }
            } else {
                action.reasons.insert("inventory_unknown".into());
            }
            for scenario in self
                .scenarios
                .iter()
                .filter(|s| s.request_id == action.request.request_id)
            {
                let mut result = json!({"outcome":scenario.outcome,"status":"unknown","authority":scenario.authority,"as_of":scenario.as_of,"independent":scenario.independent});
                if scenario.facts.is_empty() && scenario.outcome == "unanswered" {
                    result["status"] = json!("unchanged");
                } else if work >= cap {
                    partial = true;
                } else if scenario.authority == "sourced"
                    && date(&scenario.as_of)
                    && !scenario.facts.is_empty()
                    && scenario.with_requests.len() <= 1
                    && scenario.with_requests.iter().all(|id| {
                        id != &action.request.request_id
                            && scopes
                                .get(id)
                                .is_some_and(|pair| pair == &action.request.endpoints)
                    })
                    && scenario.facts.iter().all(|fact| {
                        fact.get("type").is_some()
                            && ["left", "right"].iter().all(|side| {
                                fact[*side].as_str().is_some_and(|id| {
                                    action.request.endpoints.iter().flatten().any(|e| e == id)
                                })
                            })
                    })
                {
                    work += 1;
                    if let Some(changes) = super::session::preview(session, solve, &scenario.facts)
                    {
                        result["status"] = json!(if changes.is_empty() {
                            "unchanged"
                        } else {
                            "changed"
                        });
                        result["changes"] = json!(changes);
                        result["with_requests"] = json!(scenario.with_requests);
                        let mut accepted = BTreeSet::new();
                        for change in changes {
                            if matches!(
                                change.after.outcome.as_str(),
                                "accepted" | "resolved_existing"
                            ) {
                                accepted.insert(change.surface);
                            }
                        }
                        if accepted.len() > action.affected.len()
                            || (accepted.len() == action.affected.len()
                                && scenario.with_requests.is_empty())
                        {
                            action.affected = accepted;
                            action.requires = scenario.with_requests.iter().cloned().collect();
                        }
                    }
                }
                action.effects.push(result);
            }
            let answers = action
                .effects
                .iter()
                .filter(|effect| effect["outcome"] != "unanswered")
                .collect::<Vec<_>>();
            if answers.len() >= 2 && answers.iter().all(|effect| effect["status"] != "unknown") {
                let first = &answers[0]["changes"];
                action.discrimination = if answers.iter().any(|effect| &effect["changes"] != first)
                {
                    "different_decisions"
                } else {
                    "same_decisions"
                }
                .into();
            }
            reasons.extend(action.reasons.iter().cloned());
        }
        let mut ranked = actions.into_values().collect::<Vec<_>>();
        if !self.unranked {
            ranked.sort_by(|a, b| {
                b.affected
                    .len()
                    .cmp(&a.affected.len())
                    .then_with(|| a.request.request_id.cmp(&b.request.request_id))
            });
        }
        let mut plan = Vec::new();
        let mut covered = BTreeSet::new();
        if let Some(budget) = &self.budget {
            let offers = ranked
                .iter()
                .filter(|a| a.reasons.is_empty())
                .filter_map(|a| {
                    let option = a
                        .options
                        .iter()
                        .filter(|o| {
                            o.exclusions.is_empty() && o.unit == budget.unit && o.cost.is_some()
                        })
                        .min_by_key(|o| (o.cost, &o.id))?;
                    Some((
                        a.request.request_id.clone(),
                        (option.id.clone(), option.cost?, a.items.clone()),
                    ))
                })
                .collect::<BTreeMap<_, _>>();
            let mut planned = BTreeSet::new();
            for action in &mut ranked {
                if !action.reasons.is_empty() || planned.contains(&action.request.request_id) {
                    continue;
                }
                let bundle = std::iter::once(&action.request.request_id)
                    .chain(&action.requires)
                    .filter(|id| !planned.contains(*id))
                    .collect::<Vec<_>>();
                if bundle.iter().any(|id| !offers.contains_key(*id)) {
                    action.reasons.insert("unknown_or_incompatible_cost".into());
                    continue;
                }
                let mut affected = BTreeSet::new();
                let mut cost = 0u64;
                for id in &bundle {
                    let (_, price, items) = &offers[*id];
                    cost = cost
                        .checked_add(*price)
                        .ok_or_else(|| invalid("Bundle cost overflow"))?;
                    affected.extend(items.iter().cloned());
                }
                let reviews = affected.difference(&covered).count();
                if remaining.is_none_or(|balance| cost > balance)
                    || reviews_remaining.is_none_or(|balance| reviews > balance)
                {
                    action.reasons.insert("budget".into());
                    continue;
                }
                if reviews == 0 {
                    action.reasons.insert("alternative_deferred".into());
                    continue;
                }
                remaining = remaining.map(|balance| balance - cost);
                reviews_remaining = reviews_remaining.map(|balance| balance - reviews);
                covered.extend(affected);
                for (index, id) in bundle.into_iter().enumerate() {
                    let (capability_id, cost, _) = &offers[id];
                    planned.insert(id.clone());
                    plan.push(Choice {
                        request_id: id.clone(),
                        capability_id: capability_id.clone(),
                        cost: *cost,
                        reviews: if index == 0 { reviews } else { 0 },
                    });
                }
            }
        }
        for action in &ranked {
            reasons.extend(action.reasons.iter().cloned());
        }
        let requests = ranked.len();
        ranked.truncate(limit.unwrap_or(requests));
        let omitted = requests - ranked.len();
        if partial {
            reasons.insert("work_cap".into());
        }
        if omitted > 0 {
            reasons.insert("display_limit".into());
        }
        if frontier
            .discovery
            .as_ref()
            .is_some_and(|d| d.omitted_pairs > 0)
        {
            reasons.insert("incomplete_discovery".into());
        }
        if !frontier.terminal.is_empty() {
            reasons.insert("unresolved_terminal".into());
        }
        if frontier.work_items.is_empty() && reasons.is_empty() {
            reasons.insert("no_open_work".into());
        }
        let mut provider_results = BTreeMap::new();
        for attempt in &self.attempts {
            let Some(projection) = &attempt.projection else {
                continue;
            };
            let request = &projection.request;
            let state = if request.rules_hash != solve.inputs.rules_hash
                || request.registry_snapshot != solve.inputs.registry.snapshot_hash
            {
                "superseded"
            } else if frontier.solve_hash == projection.solve_hash {
                "attempted"
            } else if solve.clusters.iter().any(|cluster| {
                cluster.outcome == "accepted"
                    && projection
                        .surfaces
                        .iter()
                        .all(|s| cluster.surfaces.contains(s))
                    && attempt
                        .evidence_ids
                        .iter()
                        .all(|id| cluster.accepting_evidence_ids.contains(id))
            }) {
                "settled"
            } else if ranked.iter().any(|a| {
                a.request.request_id == attempt.request_id
                    && a.reasons.contains("returned_insufficient")
            }) {
                "returned_insufficient"
            } else {
                "unverified_return"
            };
            provider_results.insert(attempt.id.clone(),json!({"request_id":attempt.request_id,"status":state,
                "solve_hash":frontier.solve_hash,"evidence_count":attempt.evidence_ids.len(),"withheld":projection.withheld}));
        }
        Ok(Guidance {
            provider_results,
            inventory_hash: self.capabilities.map(|options| {
                crate::witness::hash_bytes(
                    &serde_json::to_vec(&options).expect("inventory serializes"),
                )
            }),
            lease_time: now,
            items: frontier.work_items.len()
                + frontier
                    .discovery
                    .as_ref()
                    .map_or(0, |d| d.candidates.len()),
            requests,
            omitted,
            partial,
            remaining,
            reviews_remaining,
            work,
            reasons,
            ranked,
            plan,
            attempts: self.attempts,
        })
    }
}

pub(crate) fn requests(
    solve: &SessionSolveArtifact,
    requirements: &EvidenceRequirements,
    rows: &BTreeMap<&str, Vec<&ObservationView>>,
) -> Vec<EvidenceRequest> {
    let observations = rows.values().flatten().copied().collect::<Vec<_>>();
    let Some(first) = observations.first() else {
        return Vec::new();
    };
    if observations
        .iter()
        .any(|row| row.restricted || row.grain != first.grain)
        || requirements
            .endpoints
            .iter()
            .enumerate()
            .any(|(side, ids)| ids.is_empty() && requirements.incumbents[side].is_none())
    {
        return Vec::new();
    }
    let mut scope = first.context.clone();
    scope.retain(|key, value| {
        observations
            .iter()
            .all(|row| row.context.get(key) == Some(value))
    });
    let before = observations
        .iter()
        .filter_map(|row| row.as_of.clone())
        .min();
    let mut endpoints = requirements.endpoints.clone();
    let mut incumbents = requirements.incumbents.clone();
    if (&endpoints[0], &incumbents[0]) > (&endpoints[1], &incumbents[1]) {
        endpoints.swap(0, 1);
        incumbents.swap(0, 1);
    }
    let mut kinds = requirements
        .needed_kinds()
        .into_iter()
        .collect::<BTreeSet<_>>();
    if requirements.hard_stop.is_none() && !solve.authoritative_keys.is_empty() {
        kinds.insert("same_key".into());
    }
    kinds
        .into_iter()
        .map(|kind| {
            let mut request = EvidenceRequest {
                request_id: String::new(),
                grain: first.grain.clone(),
                endpoints: endpoints.clone(),
                incumbents: incumbents.clone(),
                scope: scope.clone(),
                before: before.clone(),
                rules_hash: solve.inputs.rules_hash.clone(),
                registry_snapshot: solve.inputs.registry.snapshot_hash.clone(),
                authoritative_keys: if kind == "same_key" {
                    solve.authoritative_keys.clone()
                } else {
                    Vec::new()
                },
                independent_origin_needed: kind != "same_key"
                    && requirements
                        .alternatives
                        .iter()
                        .filter(|a| a.possible)
                        .all(|a| a.additional_origins > 0),
                kind,
            };
            let bytes = serde_json::to_vec(&request).expect("request identity serializes");
            request.request_id = format!("request:{}", blake3::hash(&bytes).to_hex());
            request
        })
        .collect()
}
