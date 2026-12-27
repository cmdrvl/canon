#![forbid(unsafe_code)]

//! `same_slot` in `session derive` (bd-6iif).
//!
//! A profile declares a support operator `same_slot` with `slot_fields`, a
//! comma-separated list. Two observations of one declared entity type, from
//! different lineages, whose values for every listed field are present and equal
//! hold the same slot. Values come from `context`, else `attrs`, and are
//! compared trimmed, with runs of whitespace collapsed, ignoring case.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::anti_merge::{BasisPointScale, at_least_basis_points};
use super::session::{RawObservationSource, merge_origin_components, observation_origins};
use super::session_relationships::{DatedSpan, Validity, restricted};
use crate::temporal::relation::{IntervalBoundary, TimeInterval};
use crate::{Refusal, RefusalCode, entity::profile::EntityProfileDocument, keys::is_placeholder};

pub const SAME_SLOT_OPERATOR: &str = "same_slot";

/// A slot held by more observations than this does not identify one thing, and
/// pairing it would grow with the square of its size.
pub const MAX_SLOT_OBSERVATIONS: usize = 50;

/// What the slot operator did, reported in the derive output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SlotStats {
    /// Slots held by at least two observations of one entity type.
    pub shared_slots: usize,
    /// Slots over [`MAX_SLOT_OBSERVATIONS`], which produced nothing.
    pub oversized_slots_skipped: usize,
}

#[derive(Debug)]
pub struct SlotRule {
    pub(super) fields: Vec<String>,
    pub(super) ancestry_aware: bool,
}

/// The slot rules the profile declares, one per `same_slot` operator.
pub fn slot_rules(profile: &EntityProfileDocument) -> Result<Vec<SlotRule>, Refusal> {
    profile
        .evidence
        .support
        .iter()
        .filter(|spec| spec.op == SAME_SLOT_OPERATOR)
        .map(|spec| {
            let fields = spec
                .params
                .get("slot_fields")
                .map(|raw| raw.split(',').map(str::trim).collect::<Vec<_>>())
                .unwrap_or_default();
            if fields.is_empty() || fields.iter().any(|field| field.is_empty()) {
                return Err(Refusal {
                    code: RefusalCode::EParse,
                    message: "same_slot needs params.slot_fields: a comma-separated list of context or attrs fields".to_string(),
                    detail: json!({"operator": SAME_SLOT_OPERATOR, "field": "params.slot_fields", "writes_performed": false}),
                    next_command: Some(
                        "Add params.slot_fields to the same_slot operator, then rerun derive"
                            .to_string(),
                    ),
                });
            }
            let ancestry_aware = match spec.params.get("origin_policy").map(String::as_str) {
                None => false,
                Some("independent_ancestry") => true,
                Some(value) => return Err(Refusal {
                    code: RefusalCode::EParse,
                    message: "Invalid same_slot origin policy".to_string(),
                    detail: json!({"operator": SAME_SLOT_OPERATOR, "field": "params.origin_policy", "value": value, "writes_performed": false}),
                    next_command: Some(
                        "Use independent_ancestry or omit params.origin_policy, then rerun derive"
                            .to_string(),
                    ),
                }),
            };
            Ok(SlotRule {
                fields: fields.into_iter().map(str::to_string).collect(),
                ancestry_aware,
            })
        })
        .collect()
}

fn slot_part(observation: &Value, field: &str) -> Option<String> {
    let raw = ["context", "attrs"]
        .iter()
        .find_map(|object| observation.get(*object)?.get(field))?;
    let text = match raw {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty() && !is_placeholder(&text)).then(|| text.to_lowercase())
}

struct Holder<'a> {
    obs_id: &'a str,
    surface: &'a str,
    origins: BTreeSet<String>,
}

/// The `same_slot` assertion lines for `observations` under one field list.
pub fn slot_assertions<'a>(
    observations: impl IntoIterator<Item = &'a Value>,
    config: &SlotRule,
    namespace: &str,
    profile_hash: &str,
    stats: &mut SlotStats,
) -> Vec<Value> {
    let fields = &config.fields;
    let rule = format!("{SAME_SLOT_OPERATOR}:{}", fields.join("+"));
    let mut slots = BTreeMap::<(&str, Vec<String>), Vec<Holder<'a>>>::new();
    for observation in observations {
        let text = |name: &str| observation.get(name).and_then(Value::as_str);
        let (Some(obs_id), Some(surface), Some(entity_type), Some(source)) = (
            text("obs_id"),
            text("surface"),
            text("entity_type"),
            observation.get("source"),
        ) else {
            continue;
        };
        let origins = if config.ancestry_aware {
            serde_json::from_value::<RawObservationSource>(source.clone())
                .ok()
                .map(|source| observation_origins(&source).into_iter().flatten().collect())
                .unwrap_or_default()
        } else {
            source
                .get("lineage")
                .and_then(Value::as_str)
                .filter(|lineage| !lineage.trim().is_empty())
                .map(|lineage| BTreeSet::from([lineage.to_string()]))
                .unwrap_or_default()
        };
        if origins.is_empty() {
            continue;
        }
        let Some(values) = fields
            .iter()
            .map(|field| slot_part(observation, field))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        slots
            .entry((entity_type, values))
            .or_default()
            .push(Holder {
                obs_id,
                surface,
                origins,
            });
    }

    let mut lines = Vec::new();
    for ((_, values), mut holders) in slots {
        if holders.len() < 2 {
            continue;
        }
        stats.shared_slots += 1;
        if holders.len() > MAX_SLOT_OBSERVATIONS {
            stats.oversized_slots_skipped += 1;
            continue;
        }
        holders.sort_by_key(|holder| holder.obs_id);
        let mut components = BTreeSet::new();
        for holder in &holders {
            merge_origin_components(&mut components, BTreeSet::from([holder.origins.clone()]));
        }
        let component_by_origin = components
            .iter()
            .enumerate()
            .flat_map(|(index, origins)| origins.iter().map(move |origin| (origin, index)))
            .collect::<BTreeMap<_, _>>();
        let slot_value = fields
            .iter()
            .cloned()
            .zip(values.into_iter().map(Value::String))
            .collect::<Map<_, _>>();
        // one spelling is one node in solve, so such a pair says nothing
        let mut paired = BTreeSet::new();
        for (index, left) in holders.iter().enumerate() {
            for right in &holders[index + 1..] {
                if component_by_origin[left.origins.first().expect("nonempty origins")]
                    == component_by_origin[right.origins.first().expect("nonempty origins")]
                    || left.surface == right.surface
                    || !paired.insert((left.obs_id, right.obs_id))
                {
                    continue;
                }
                lines.push(json!({
                    "type": SAME_SLOT_OPERATOR,
                    "left": left.obs_id,
                    "right": right.obs_id,
                    "basis": {
                        "rule": rule,
                        "slot_fields": fields,
                        "slot_value": slot_value,
                        "applies_to": "observation",
                        "explanation": if config.ancestry_aware {
                            "independent origins state the same slot"
                        } else {
                            "two lineages state the same slot"
                        },
                    },
                    "source": {"channel": "canon", "id": format!("derive:{rule}")},
                    "asserted_by": format!("canon:{namespace}:{rule}@{profile_hash}"),
                }));
            }
        }
    }
    lines
}

/// Observation-level incompatibilities run before representative selection.
/// Parameters are deliberately separate from the candidate scorer's tolerance.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ScopedConflict {
    version: String,
    pub(super) id: String,
    group_by: Vec<String>,
    #[serde(default)]
    when: BTreeMap<String, String>,
    time: Window,
    field: String,
    #[serde(default)]
    ignored: BTreeSet<String>,
    comparison: Comparison,
    max_pair_checks: usize,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Window {
    Instant { field: String },
    Interval { start: String, end: String },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Comparison {
    MinimumBps { minimum: u32, unit: Unit },
    Disjoint { groups: Vec<BTreeSet<String>> },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Unit {
    Percent,
    Fraction,
    BasisPoints,
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopedStats {
    eligible: usize,
    excluded: usize,
    compared: usize,
    conflicted: usize,
    unresolved: usize,
}

fn scoped_error(message: &str) -> Refusal {
    Refusal {
        code: RefusalCode::EParse,
        message: message.into(),
        detail: json!({"operator":"attribute_conflict","parameter":"scoped","writes_performed":false}),
        next_command: Some(
            "Check the scoped rule and its comparison budget, then rerun session derive".into(),
        ),
    }
}

pub(super) fn scoped_rules(
    profile: &EntityProfileDocument,
) -> Result<Vec<ScopedConflict>, Refusal> {
    let mut rules = Vec::new();
    let mut ids = BTreeSet::new();
    for spec in &profile.evidence.cannot_link {
        let Some(raw) = spec.params.get("scoped") else {
            continue;
        };
        let rule: ScopedConflict =
            serde_json::from_str(raw).map_err(|e| scoped_error(&e.to_string()))?;
        let valid_field = |name: &String| {
            (name.starts_with("/attrs/") || name.starts_with("/context/"))
                && name
                    .rsplit('/')
                    .next()
                    .is_some_and(|part| !part.trim().is_empty())
        };
        let valid_time = match &rule.time {
            Window::Instant { field } => valid_field(field),
            Window::Interval { start, end } => {
                valid_field(start) && valid_field(end) && start != end
            }
        };
        let valid_comparison = match &rule.comparison {
            Comparison::MinimumBps { minimum, .. } => *minimum > 0,
            Comparison::Disjoint { groups } => {
                let mut seen = BTreeSet::new();
                groups.len() >= 2
                    && groups.iter().all(|g| {
                        !g.is_empty()
                            && g.iter().all(|v| {
                                !v.trim().is_empty() && !rule.ignored.contains(v) && seen.insert(v)
                            })
                    })
            }
        };
        if spec.op != "attribute_conflict"
            || spec.params.len() != 1
            || spec.view.is_some()
            || rule.version != "canon.session.scoped_conflict.v1"
            || rule.id.trim().is_empty()
            || !ids.insert(rule.id.clone())
            || rule.max_pair_checks == 0
            || rule.group_by.is_empty()
            || !rule
                .group_by
                .iter()
                .chain(rule.when.keys())
                .all(valid_field)
            || rule.when.values().any(|v| v.trim().is_empty())
            || !valid_field(&rule.field)
            || !valid_comparison
            || !valid_time
        {
            return Err(scoped_error("Invalid scoped conflict rule"));
        }
        rules.push(rule);
    }
    Ok(rules)
}

fn scoped_value(row: &Value, name: &str) -> Option<String> {
    let value = row.pointer(name)?;
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    (!text.trim().is_empty() && !is_placeholder(&text)).then_some(text)
}

struct ScopedRow<'a> {
    id: &'a str,
    value: String,
    dates: DatedSpan,
    window: Validity,
    origins: BTreeSet<String>,
}

impl ScopedConflict {
    fn row<'a>(&self, row: &'a Value) -> Option<ScopedRow<'a>> {
        let value = scoped_value(row, &self.field)?;
        if self.ignored.contains(&value) {
            return None;
        }
        let window = match &self.time {
            Window::Instant { field } => Validity::Instant {
                at: scoped_value(row, field)?,
            },
            Window::Interval { start, end } => Validity::Interval {
                interval: TimeInterval {
                    start_at: Some(scoped_value(row, start)?),
                    end_at: Some(scoped_value(row, end)?),
                    end_bound: IntervalBoundary::Exclusive,
                    ..TimeInterval::default()
                },
            },
        };
        let source = serde_json::from_value::<RawObservationSource>(row["source"].clone()).ok()?;
        let origins = observation_origins(&source)
            .into_iter()
            .flatten()
            .collect::<BTreeSet<_>>();
        if origins.is_empty() {
            return None;
        }
        Some(ScopedRow {
            id: row["obs_id"].as_str()?,
            value,
            dates: DatedSpan::from_validity(&window)?,
            window,
            origins,
        })
    }

    fn compare(&self, left: &str, right: &str) -> Option<bool> {
        match &self.comparison {
            Comparison::MinimumBps { minimum, unit } => {
                let scale = match unit {
                    Unit::Percent => BasisPointScale::Percent,
                    Unit::Fraction => BasisPointScale::Unit,
                    Unit::BasisPoints => BasisPointScale::BasisPoints,
                };
                at_least_basis_points(left, right, *minimum, scale)
            }
            Comparison::Disjoint { groups } => {
                let group = |value: &str| groups.iter().position(|g| g.contains(value));
                Some(group(left)? != group(right)?)
            }
        }
    }

    pub(super) fn assertions(
        &self,
        observations: &[Value],
        namespace: &str,
        hash: &str,
        lines: &mut BTreeMap<String, Value>,
    ) -> Result<ScopedStats, Refusal> {
        let mut stats = ScopedStats::default();
        let mut groups = BTreeMap::<(&str, Vec<String>), Vec<ScopedRow<'_>>>::new();
        let mut components = BTreeSet::new();
        for row in observations {
            if restricted(row)
                || self
                    .when
                    .iter()
                    .any(|(k, v)| scoped_value(row, k).as_ref() != Some(v))
            {
                stats.excluded += 1;
                continue;
            }
            let group = self
                .group_by
                .iter()
                .map(|field| scoped_value(row, field))
                .collect::<Option<Vec<_>>>();
            let (Some(group), Some(item), Some(kind)) =
                (group, self.row(row), row["entity_type"].as_str())
            else {
                stats.unresolved += 1;
                continue;
            };
            merge_origin_components(&mut components, BTreeSet::from([item.origins.clone()]));
            groups.entry((kind, group)).or_default().push(item);
            stats.eligible += 1;
        }
        let origins = components
            .iter()
            .enumerate()
            .flat_map(|(i, group)| group.iter().map(move |origin| (origin, i)))
            .collect::<BTreeMap<_, _>>();
        let operator = format!("attribute_conflict:{}", self.id);
        let mut checks = 0;
        for ((_, group), members) in groups {
            for (index, left) in members.iter().enumerate() {
                for right in &members[index + 1..] {
                    checks += 1;
                    if checks > self.max_pair_checks {
                        return Err(scoped_error("Scoped conflict comparison budget exhausted"));
                    }
                    if origins[left.origins.first().expect("origins")]
                        == origins[right.origins.first().expect("origins")]
                        || !left.dates.overlaps(&right.dates)
                    {
                        continue;
                    }
                    let Some(conflict) = self.compare(&left.value, &right.value) else {
                        stats.unresolved += 1;
                        continue;
                    };
                    stats.compared += 1;
                    if !conflict {
                        continue;
                    }
                    stats.conflicted += 1;
                    let assertion = json!({
                        "type":"distinct","left":left.id,"right":right.id,
                        "basis":{"rule":operator,"profile_hash":hash,"authority":"authoritative_incompatibility",
                            "applies_to":"observation","field":self.field,"comparison":self.comparison,
                            "group_by":self.group_by,"group":group,"when":self.when,"decision":"distinct",
                            "values":[left.value,right.value],"windows":[left.window,right.window],
                            "origins":[left.origins,right.origins]},
                        "source":{"channel":"canon","id":format!("derive:{operator}")},
                        "asserted_by":format!("canon:{namespace}:{operator}@{hash}")
                    });
                    lines.insert(assertion.to_string(), assertion);
                }
            }
        }
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_units_and_half_open_dates_have_distinct_boundaries() {
        for (value, scale) in [
            ("0.50", BasisPointScale::Percent),
            ("0.005", BasisPointScale::Unit),
            ("50", BasisPointScale::BasisPoints),
        ] {
            assert_eq!(at_least_basis_points(value, "0", 50, scale), Some(true));
        }
        assert_eq!(
            at_least_basis_points("0.499999", "0", 50, BasisPointScale::Percent),
            Some(false)
        );
        assert_eq!(
            at_least_basis_points("0.500001", "0", 50, BasisPointScale::Percent),
            Some(true)
        );
        assert_eq!(
            at_least_basis_points("1e3", "0", 50, BasisPointScale::Percent),
            None
        );
        assert_eq!(
            at_least_basis_points(
                "9999999999999999999999999999999999999999",
                "0",
                50,
                BasisPointScale::Percent
            ),
            None
        );
        let span = |start: &str, end: &str| {
            DatedSpan::from_validity(&Validity::Interval {
                interval: TimeInterval {
                    start_at: Some(start.into()),
                    end_at: Some(end.into()),
                    end_bound: IntervalBoundary::Exclusive,
                    ..TimeInterval::default()
                },
            })
            .unwrap()
        };
        let first = span("2026-01-01", "2026-01-15");
        assert!(first.overlaps(&span("2026-01-14", "2026-01-31")));
        assert!(!first.overlaps(&span("2026-01-15", "2026-01-31")));
        assert!(!first.overlaps(&span("2026-01-01T00:00:00Z", "2026-01-15T00:00:00Z")));
    }
    fn row(obs_id: &str, entity_type: &str, lineage: &str, surface: &str, loan: Value) -> Value {
        json!({
            "obs_id": obs_id,
            "entity_type": entity_type,
            "surface": surface,
            "context": {"deal_id": "D 1", "loan_id": loan},
            "attrs": {"role": "Borrower"},
            "source": {"lineage": lineage},
        })
    }

    fn run(rows: &[Value]) -> (Vec<Value>, SlotStats) {
        let config = SlotRule {
            fields: ["deal_id", "loan_id", "role"].map(str::to_string).to_vec(),
            ancestry_aware: false,
        };
        let mut stats = SlotStats::default();
        let lines = slot_assertions(rows, &config, "p", "h", &mut stats);
        (lines, stats)
    }

    #[test]
    fn one_type_two_lineages_and_a_complete_equal_slot_make_one_record() {
        let (lines, stats) = run(&[
            row("b", "org", "two", "Acme Co", json!(" 7 ")),
            row("a", "org", "one", "Acme", json!(7)),
        ]);
        assert_eq!(stats.shared_slots, 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["left"], "a");
        assert_eq!(lines[0]["right"], "b");
        assert_eq!(
            lines[0]["basis"]["slot_value"],
            json!({"deal_id": "d 1", "loan_id": "7", "role": "borrower"})
        );
        assert_eq!(lines[0]["basis"]["applies_to"], "observation");
    }

    #[test]
    fn incomplete_slots_other_types_and_single_lineages_make_nothing() {
        for loan in [json!(""), json!("  "), json!("N/A"), json!(null)] {
            let (lines, _) = run(&[
                row("a", "org", "one", "Acme", loan.clone()),
                row("b", "org", "two", "Acme Co", loan.clone()),
            ]);
            assert!(lines.is_empty(), "{loan}: {lines:?}");
        }
        let (other_type, _) = run(&[
            row("a", "org", "one", "Acme", json!("7")),
            row("b", "person", "two", "Acme Co", json!("7")),
        ]);
        assert!(other_type.is_empty(), "{other_type:?}");
        let (one_lineage, _) = run(&[
            row("a", "org", "one", "Acme", json!("7")),
            row("b", "org", "one", "Acme Co", json!("7")),
        ]);
        assert!(one_lineage.is_empty(), "{one_lineage:?}");
    }

    #[test]
    fn a_slot_shared_too_widely_is_counted_and_skipped() {
        let rows = (0..=MAX_SLOT_OBSERVATIONS)
            .map(|index| {
                row(
                    &format!("o{index}"),
                    "org",
                    &format!("l{index}"),
                    &format!("Name {index}"),
                    json!("7"),
                )
            })
            .collect::<Vec<_>>();
        let (lines, stats) = run(&rows);
        assert!(lines.is_empty());
        assert_eq!(stats.oversized_slots_skipped, 1);
    }
}
