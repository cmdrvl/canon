#![forbid(unsafe_code)]

//! Party grains, the relations that may cross them, and the fund-series veto
//! for the shared session solver.
//!
//! This mirrors [`super::place`] for people and firms. It supplies vocabulary
//! only; it owns no second solver.
//!
//! * A **grain** is an `entity_type` (`person`, `org`, `trust`, `fund`,
//!   `spe`). Each grain is its own registry kind, so a person and the trust
//!   that carries their name never share a node, a cluster or an id.
//! * A **relation** (`trust_of`, `sponsors`, `guarantees`, `manages`,
//!   `controls`, `subsidiary_of`) is the only evidence allowed to cross two
//!   party grains, and only along the triples in [`CROSS_GRAIN`]. It is a
//!   relation, never identity. Any other evidence between two party grains is
//!   contradicted as `grain_mismatch`.
//! * The **fund-series veto**: two names that differ only in a trailing series
//!   number (`Fund II` and `Fund III`) are different vehicles. Derive writes a
//!   `distinct` record with `basis.rule` [`FUND_SERIES_RULE`] for such a pair.

use crate::namekit::legal_suffix::normalize_legal_forms;

/// The party entity grains.
pub const GRAINS: &[&str] = &["person", "org", "trust", "fund", "spe"];

/// Relations between parties. `trust_of` is also in the engine's own relation
/// list; the others are written under [`PARTY_RELATION_VOCABULARY`].
pub const PARTY_RELATIONS: &[&str] = &[
    "trust_of",
    "sponsors",
    "guarantees",
    "manages",
    "controls",
    "subsidiary_of",
];

/// The vocabulary of a committed party relation fact other than `trust_of`.
pub const PARTY_RELATION_VOCABULARY: &str = "canon.entity.session.party_relations";

/// `basis.rule` of the `distinct` record derive writes for two names that
/// differ only in their series number.
pub const FUND_SERIES_RULE: &str = "distinct_fund_series";

/// `(relation, subject grain, object grain)` triples that may cross grains.
/// The subject is the party the relation is read from: a trust is the
/// `trust_of` a person, an org `sponsors` an spe, an spe is the
/// `subsidiary_of` an org.
const CROSS_GRAIN: &[(&str, &str, &str)] = &[
    ("trust_of", "trust", "person"),
    ("trust_of", "trust", "org"),
    ("sponsors", "org", "spe"),
    ("sponsors", "org", "fund"),
    ("sponsors", "person", "spe"),
    ("sponsors", "person", "fund"),
    ("sponsors", "fund", "spe"),
    ("guarantees", "person", "spe"),
    ("guarantees", "person", "org"),
    ("guarantees", "person", "fund"),
    ("guarantees", "person", "trust"),
    ("guarantees", "org", "spe"),
    ("guarantees", "org", "fund"),
    ("guarantees", "fund", "spe"),
    ("manages", "org", "fund"),
    ("manages", "org", "spe"),
    ("manages", "org", "trust"),
    ("manages", "person", "fund"),
    ("manages", "person", "spe"),
    ("manages", "person", "trust"),
    ("controls", "person", "org"),
    ("controls", "person", "spe"),
    ("controls", "person", "fund"),
    ("controls", "person", "trust"),
    ("controls", "org", "spe"),
    ("controls", "org", "fund"),
    ("controls", "org", "trust"),
    ("controls", "trust", "org"),
    ("controls", "trust", "spe"),
    ("controls", "fund", "spe"),
    ("controls", "fund", "org"),
    ("subsidiary_of", "spe", "org"),
    ("subsidiary_of", "spe", "fund"),
    ("subsidiary_of", "spe", "trust"),
    ("subsidiary_of", "fund", "org"),
];

pub fn is_party_grain(entity_type: &str) -> bool {
    GRAINS.contains(&entity_type)
}

pub fn is_party_relation(relation: &str) -> bool {
    PARTY_RELATIONS.contains(&relation)
}

/// Whether `relation` may link a `subject_grain` to a different `object_grain`.
pub fn relation_allows(relation: &str, subject_grain: &str, object_grain: &str) -> bool {
    CROSS_GRAIN.iter().any(|(name, subject, object)| {
        *name == relation && *subject == subject_grain && *object == object_grain
    })
}

/// A name read as a stem and a trailing series number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FundSeries {
    /// The name without its legal form and series token, lowercased.
    pub stem: String,
    pub series: u32,
    /// The series token as written, lowercased (`iii`, `3`).
    pub token: String,
}

impl FundSeries {
    /// The comparable form of the whole name: the stem and the series number,
    /// so `Fund III` and `Fund 3` are one key and `Fund II` is another.
    pub fn key(&self) -> String {
        format!("{} #{}", self.stem, self.series)
    }
}

/// Read a trailing series number off a name: a Roman numeral (`I` to
/// `CCCXCIX`) or an Arabic number of up to four digits, after any legal form
/// (`Apex Capital Fund II, LP`). A name with nothing before the token, or with
/// no such token, has no series.
pub fn fund_series(surface: &str) -> Option<FundSeries> {
    let form = normalize_legal_forms(surface);
    let legal_tokens = form
        .steps
        .iter()
        .filter_map(|step| step.strip_prefix("legal_form:"))
        .map(|term| term.split_whitespace().count())
        .sum::<usize>();
    let mut tokens = form
        .normalized
        .split_whitespace()
        .map(|token| {
            token
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .collect::<Vec<_>>();
    tokens.truncate(tokens.len().saturating_sub(legal_tokens));
    tokens.retain(|token| !token.is_empty());
    let token = tokens.pop()?;
    let series = arabic_series(&token).or_else(|| roman_series(&token))?;
    if tokens.is_empty() {
        return None;
    }
    Some(FundSeries {
        stem: tokens.join(" "),
        series,
        token,
    })
}

/// Whether two names are the same stem with different series numbers.
pub fn fund_series_conflict(left: &str, right: &str) -> Option<(FundSeries, FundSeries)> {
    let (left, right) = (fund_series(left)?, fund_series(right)?);
    (left.stem == right.stem && left.series != right.series).then_some((left, right))
}

fn arabic_series(token: &str) -> Option<u32> {
    if token.is_empty() || token.len() > 4 || !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    token.parse().ok().filter(|series| *series > 0)
}

/// A Roman numeral in its standard spelling, 1 to 399. A token that only
/// happens to use the letters (`ill`, `civic`, `iiii`) is not one.
fn roman_series(token: &str) -> Option<u32> {
    if token.is_empty() || token.len() > 9 {
        return None;
    }
    let mut total = 0_u32;
    let mut previous = 0_u32;
    for letter in token.chars().rev() {
        let value = match letter {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        };
        if value < previous {
            total = total.checked_sub(value)?;
        } else {
            total += value;
            previous = value;
        }
    }
    (total > 0 && total < 400 && to_roman(total) == token).then_some(total)
}

fn to_roman(mut value: u32) -> String {
    let mut out = String::new();
    for (amount, letters) in [
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while value >= amount {
            out.push_str(letters);
            value -= amount;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relations_cross_grains_only_along_the_listed_triples() {
        assert!(relation_allows("trust_of", "trust", "person"));
        assert!(!relation_allows("trust_of", "person", "trust"));
        assert!(relation_allows("sponsors", "org", "spe"));
        assert!(relation_allows("guarantees", "person", "spe"));
        assert!(relation_allows("manages", "org", "fund"));
        assert!(!relation_allows("manages", "fund", "org"));
        assert!(relation_allows("subsidiary_of", "spe", "org"));
        assert!(!relation_allows("part_of", "trust", "person"));
        for (relation, subject, object) in CROSS_GRAIN {
            assert!(is_party_relation(relation), "{relation}");
            assert!(is_party_grain(subject) && is_party_grain(object));
            assert_ne!(subject, object, "{relation} is a cross-grain triple");
        }
    }

    #[test]
    fn a_trailing_series_number_is_read_after_the_legal_form() {
        let second = fund_series("Apex Capital Fund II, LP").expect("series");
        assert_eq!(second.stem, "apex capital fund");
        assert_eq!(second.series, 2);
        assert_eq!(second.token, "ii");
        assert_eq!(fund_series("Beacon Capital VIII").unwrap().series, 8);
        assert_eq!(fund_series("Beacon Capital IX").unwrap().series, 9);
        assert_eq!(fund_series("Beacon Capital X").unwrap().series, 10);
        assert_eq!(fund_series("Harbor Credit Fund 3 LLC").unwrap().series, 3);
        // Roman and Arabic spellings of one series are one key.
        assert_eq!(
            fund_series("Harbor Credit Fund III").unwrap().key(),
            fund_series("HARBOR CREDIT FUND 3, L.P.").unwrap().key()
        );
    }

    #[test]
    fn names_without_a_series_have_none() {
        for name in [
            "Apex Capital Fund, LP",
            "Beacon Capital",
            "Civic Mill",
            "Quill Hill",
            "III",
            "Fund IIII",
            "Harbor 12345",
            "",
        ] {
            assert_eq!(fund_series(name), None, "{name}");
        }
    }

    #[test]
    fn a_conflict_needs_the_same_stem_and_two_different_series() {
        assert!(
            fund_series_conflict("Apex Capital Fund II, LP", "Apex Capital Fund III, LP").is_some()
        );
        assert!(fund_series_conflict("Beacon Capital VIII", "Beacon Capital IX").is_some());
        // Same series, different spelling: not a conflict.
        assert!(fund_series_conflict("Beacon Capital IX", "BEACON CAPITAL 9").is_none());
        // Different stems.
        assert!(fund_series_conflict("Apex Capital Fund II", "Beacon Capital III").is_none());
        // One side has no series: nothing is known.
        assert!(fund_series_conflict("Apex Capital Fund", "Apex Capital Fund II").is_none());
    }
}
