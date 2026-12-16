//! Table-driven cleanup for source footnote marks and security descriptions.
//!
//! These transforms are deliberately narrower than general punctuation
//! normalization. Bare debt descriptions require a recognized legal form at
//! the end of the issuer name.

use super::legal_suffix::has_terminal_legal_form;
use serde::Serialize;

pub const NAMEKIT_FOOTNOTE_MARKS_VERSION: &str = "canon_namekit_footnote_marks.v1";
pub const NAMEKIT_SECURITY_TAIL_VERSION: &str = "canon_namekit_security_tail.v1";

const FOOTNOTE_MARKS: &[char] = &['#', '^', '~', '*', '†', '‡', '§', '@', '&', '<'];
const SUPERSCRIPT_DIGITS: &[char] = &['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
const SUPERSCRIPT_LETTERS: &[char] = &[
    'ᵃ', 'ᵇ', 'ᶜ', 'ᵈ', 'ᵉ', 'ᶠ', 'ᵍ', 'ʰ', 'ⁱ', 'ʲ', 'ᵏ', 'ˡ', 'ᵐ', 'ⁿ', 'ᵒ', 'ᵖ', 'ʳ', 'ˢ', 'ᵗ',
    'ᵘ', 'ᵛ', 'ʷ', 'ˣ', 'ʸ', 'ᶻ',
];
/// ASCII parentheses and the superscript pair U+207D/U+207E.
const PARENTHESES: &[(char, char)] = &[('(', ')'), ('⁽', '⁾')];

/// The result of one listed, lossy name transform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StripNormalization {
    pub raw: String,
    pub normalized: String,
    pub removed: Option<String>,
    pub step: Option<String>,
}

impl StripNormalization {
    fn unchanged(raw: &str) -> Self {
        Self {
            raw: raw.to_string(),
            normalized: raw.to_string(),
            removed: None,
            step: None,
        }
    }
}

/// Remove terminal source footnote marks, including numeric/lowercase letter
/// markers in ASCII or superscript parentheses and Unicode superscript digits.
pub fn strip_footnote_marks(input: &str) -> StripNormalization {
    let mut end = input.len();
    let mut changed = false;

    loop {
        let trimmed_end = input[..end].trim_end().len();
        if trimmed_end != end {
            end = trimmed_end;
        }

        let mut removed_mark = false;
        while let Some((start, character)) = input[..end].char_indices().next_back() {
            if is_footnote_mark(character)
                || (character == '+' && plus_follows_footnote_or_legal_form(&input[..start]))
            {
                end = start;
                changed = true;
                removed_mark = true;
            } else {
                break;
            }
        }
        if removed_mark {
            continue;
        }

        if let Some(open) = parenthesized_footnote_start(&input[..end]) {
            end = open;
            changed = true;
            continue;
        }
        break;
    }

    if !changed {
        return StripNormalization::unchanged(input);
    }
    StripNormalization {
        raw: input.to_string(),
        normalized: input[..end].trim_end().to_string(),
        removed: Some(input[end..].trim().to_string()),
        step: Some("footnote_marks".to_string()),
    }
}

fn is_footnote_mark(character: char) -> bool {
    FOOTNOTE_MARKS.contains(&character) || SUPERSCRIPT_DIGITS.contains(&character)
}

fn plus_follows_footnote_or_legal_form(prefix: &str) -> bool {
    prefix.chars().next_back().is_some_and(is_footnote_mark)
        || parenthesized_footnote_start(prefix).is_some()
        || (prefix.ends_with(|c: char| c.is_alphanumeric() || c == '.')
            && has_terminal_legal_form(prefix))
}

/// Byte offset of a terminal parenthesized footnote marker, if `input` ends in one.
fn parenthesized_footnote_start(input: &str) -> Option<usize> {
    PARENTHESES.iter().find_map(|&(open, close)| {
        let body = input.strip_suffix(close)?;
        let start = body.rfind(open)?;
        is_parenthesized_footnote(&body[start + open.len_utf8()..]).then_some(start)
    })
}

fn is_parenthesized_footnote(content: &str) -> bool {
    let trimmed = content.trim();
    !trimmed.is_empty()
        && trimmed.chars().all(|character| {
            character.is_ascii_digit()
                || character.is_ascii_lowercase()
                || character.is_ascii_whitespace()
                || matches!(character, ',' | ';')
                || SUPERSCRIPT_DIGITS.contains(&character)
                || SUPERSCRIPT_LETTERS.contains(&character)
        })
}

/// Remove one recognized terminal instrument description. A debt tranche can
/// also follow an issuer's legal form directly.
pub fn strip_security_tail(input: &str) -> StripNormalization {
    let mut candidates = Vec::new();
    for separator in [" - ", ", "] {
        if let Some(index) = input.rfind(separator) {
            let suffix_start = index + separator.len();
            if let Some(step) = security_tail_step(&input[suffix_start..]) {
                candidates.push((index, suffix_start, step));
            }
        }
    }
    if input.ends_with(')')
        && let Some(index) = input.rfind(" (")
    {
        let suffix_start = index + 2;
        if let Some(step) = security_tail_step(&input[suffix_start..input.len() - 1]) {
            candidates.push((index, suffix_start, step));
        }
    }

    let delimited = candidates.into_iter().max_by_key(|item| item.0);
    let post_legal = post_legal_debt_tail(input)
        .filter(|&(index, _)| delimited.as_ref().is_none_or(|existing| index < existing.0))
        .map(|(index, start)| {
            let step = security_tail_step(&input[start..])
                .unwrap_or_else(|| "security_tail:debt_tranche".to_string());
            (index, start, step)
        });
    let Some((index, suffix_start, step)) = post_legal.or(delimited) else {
        return StripNormalization::unchanged(input);
    };
    StripNormalization {
        raw: input.to_string(),
        normalized: input[..index].trim_end().to_string(),
        removed: Some(
            input[suffix_start..]
                .trim_end_matches(')')
                .trim()
                .to_string(),
        ),
        step: Some(step),
    }
}

fn is_debt_separator(character: char) -> bool {
    character.is_whitespace() || matches!(character, ',' | '-')
}

fn post_legal_debt_tail(input: &str) -> Option<(usize, usize)> {
    // Collect tokens with their byte offsets so the explanation can keep the
    // original punctuation and casing.
    let mut tokens = Vec::new();
    let mut offset = 0;
    for token in input.split(is_debt_separator) {
        if !token.is_empty() {
            tokens.push((offset, token.to_ascii_lowercase()));
        }
        offset += token.len();
        if let Some(separator) = input[offset..].chars().next() {
            offset += separator.len_utf8();
        }
    }

    for end in [tokens.len(), tokens.len().saturating_sub(1)] {
        if end < tokens.len() && !is_tranche_designation(&tokens[end].1) {
            continue;
        }
        if let Some(head) = DEBT_HEADS
            .iter()
            .find_map(|phrase| phrase_start(&tokens, end, phrase))
        {
            let start = debt_modifier_start(&tokens, head);
            let suffix_start = tokens[start].0;
            let issuer = input[..suffix_start].trim_end_matches(is_debt_separator);
            if has_terminal_legal_form(issuer) {
                return Some((issuer.len(), suffix_start));
            }
        }
    }
    None
}

const DEBT_HEADS: &[&[&str]] = &[
    &["revolving", "credit", "facility"],
    &["revolving", "credit", "loan"],
    &["revolving", "credit"],
    &["revolving", "loan"],
    &["term", "loan"],
    &["revolver"],
    &["ddtl"],
];

const DEBT_MODIFIERS: &[&[&str]] = &[
    &["first", "lien"],
    &["second", "lien"],
    &["1st", "lien"],
    &["2nd", "lien"],
    &["last", "out"],
    &["senior", "secured"],
    &["delayed", "draw"],
    &["delay", "draw"],
    &["incremental"],
    &["initial"],
];

fn phrase_start(tokens: &[(usize, String)], end: usize, phrase: &[&str]) -> Option<usize> {
    let start = end.checked_sub(phrase.len())?;
    tokens[start..end]
        .iter()
        .map(|(_, token)| token.as_str())
        .eq(phrase.iter().copied())
        .then_some(start)
}

fn debt_modifier_start(tokens: &[(usize, String)], mut end: usize) -> usize {
    while let Some(start) = amendment_start(tokens, end).or_else(|| {
        DEBT_MODIFIERS
            .iter()
            .find_map(|phrase| phrase_start(tokens, end, phrase))
    }) {
        end = start;
    }
    end
}

fn amendment_start(tokens: &[(usize, String)], end: usize) -> Option<usize> {
    if let Some((start, number, label, amendment)) = end.checked_sub(3).map(|start| {
        (
            start,
            &tokens[start + 2].1,
            &tokens[start + 1].1,
            &tokens[start].1,
        )
    }) && amendment == "amendment"
        && matches!(label.as_str(), "no" | "no.")
        && number.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Some(start);
    }
    let start = end.checked_sub(2)?;
    let ordinal = tokens[start].1.as_str();
    let named_ordinal = matches!(
        ordinal,
        "first"
            | "second"
            | "third"
            | "fourth"
            | "fifth"
            | "sixth"
            | "seventh"
            | "eighth"
            | "ninth"
            | "tenth"
    );
    let numbered_ordinal = ["st", "nd", "rd", "th"].iter().any(|suffix| {
        ordinal.strip_suffix(suffix).is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
    });
    (tokens[start + 1].1 == "amendment" && (named_ordinal || numbered_ordinal)).then_some(start)
}

fn is_tranche_designation(token: &str) -> bool {
    token.len() == 1 && token.as_bytes()[0].is_ascii_alphanumeric()
}

const FIXED_SECURITY_TAILS: &[(&str, &str)] = &[
    ("first lien term loan", "security_tail:first_lien_term_loan"),
    (
        "second lien term loan",
        "security_tail:second_lien_term_loan",
    ),
    ("lp interests", "security_tail:lp_interests"),
    ("delayed draw", "security_tail:delayed_draw"),
    ("term loan", "security_tail:term_loan"),
    ("first lien", "security_tail:first_lien"),
    ("second lien", "security_tail:second_lien"),
    ("common units", "security_tail:common_units"),
    ("common shares", "security_tail:common_shares"),
    ("preferred units", "security_tail:preferred_units"),
    ("preferred shares", "security_tail:preferred_shares"),
    ("warrants", "security_tail:warrants"),
    ("revolver", "security_tail:revolver"),
    ("preferred", "security_tail:preferred"),
    ("common", "security_tail:common"),
    ("units", "security_tail:units"),
    ("shares", "security_tail:shares"),
    ("notes", "security_tail:notes"),
];

fn security_tail_step(raw: &str) -> Option<String> {
    let normalized = raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some((_, step)) = FIXED_SECURITY_TAILS
        .iter()
        .find(|(tail, _)| *tail == normalized)
    {
        return Some((*step).to_string());
    }

    let tokens = normalized.split_whitespace().collect::<Vec<_>>();
    if tokens.len() >= 3
        && matches!(tokens[0], "class" | "series")
        && tokens[1].len() == 1
        && tokens[1]
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        let instrument = tokens[2..].join("_");
        if matches!(
            instrument.as_str(),
            "common"
                | "preferred"
                | "units"
                | "shares"
                | "common_units"
                | "common_shares"
                | "preferred_units"
                | "preferred_shares"
                | "warrants"
        ) {
            return Some(format!(
                "security_tail:{}_{}_{}",
                tokens[0], tokens[1], instrument
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{strip_footnote_marks, strip_security_tail};

    #[test]
    fn strips_table_driven_footnotes_without_touching_name_tokens() {
        for (raw, expected) in [
            ("ACP Avenu Midco LLC (14)", "ACP Avenu Midco LLC"),
            ("ACP Avenu Midco LLC (a)(b)", "ACP Avenu Midco LLC"),
            ("Acme Holdings LLC#^~", "Acme Holdings LLC"),
            ("Acme Holdings LLC¹²", "Acme Holdings LLC"),
            ("Databricks Inc⁽⁷⁾⁽⁸⁾⁽¹²⁾", "Databricks Inc"),
            ("Acme Holdings LLC ⁽ᵃ⁾", "Acme Holdings LLC"),
            ("Acme Holdings LLC⁽⁶⁾(7)", "Acme Holdings LLC"),
            (
                "CP Atlas Buyer Inc (American Bath)⁽⁸⁾",
                "CP Atlas Buyer Inc (American Bath)",
            ),
        ] {
            let result = strip_footnote_marks(raw);
            assert_eq!(result.normalized, expected, "{raw}");
            assert_eq!(result.step.as_deref(), Some("footnote_marks"));
            assert!(result.removed.is_some(), "{raw}");
        }
        for raw in [
            "Acme (USA) Inc",
            "Acme (Holdings) Inc",
            "Acme (Delaware) Inc",
            "Acme (f/k/a Old Name) Inc",
            "Series 2021-1 Trust",
            "Acme ⁽USA⁾",
            "Acme Inc⁾",
        ] {
            assert_eq!(strip_footnote_marks(raw).normalized, raw, "{raw}");
        }
    }

    #[test]
    fn strips_complete_security_tails_only_after_declared_separators() {
        let cases = [
            (
                "Acme Holdings, Inc. - Class A Common Units",
                "Acme Holdings, Inc.",
                "security_tail:class_a_common_units",
            ),
            (
                "Acme Holdings Inc - Series B Preferred",
                "Acme Holdings Inc",
                "security_tail:series_b_preferred",
            ),
            (
                "Acme Holdings, Inc., Warrants",
                "Acme Holdings, Inc.",
                "security_tail:warrants",
            ),
            (
                "Acme Holdings (Revolver)",
                "Acme Holdings",
                "security_tail:revolver",
            ),
            (
                "Acme Holdings - First Lien Term Loan",
                "Acme Holdings",
                "security_tail:first_lien_term_loan",
            ),
        ];
        for (raw, expected, step) in cases {
            let result = strip_security_tail(raw);
            assert_eq!(result.normalized, expected, "{raw}");
            assert_eq!(result.step.as_deref(), Some(step));
            assert!(result.removed.is_some(), "{raw}");
        }
    }

    #[test]
    fn strips_terminal_footnotes_but_preserves_brand_punctuation() {
        for (raw, expected, removed) in [
            ("Proofpoint, Inc.#&@", "Proofpoint, Inc.", "#&@"),
            ("BradyPLUS Holdings@", "BradyPLUS Holdings", "@"),
            (
                "AOT Packaging Products Acquisitionco, LLC #@",
                "AOT Packaging Products Acquisitionco, LLC",
                "#@",
            ),
            (
                "Accelya Lux Finco S.A.R.L.<+",
                "Accelya Lux Finco S.A.R.L.",
                "<+",
            ),
            ("J.S. Held Holdings, LLC#+", "J.S. Held Holdings, LLC", "#+"),
            ("A & B, Inc.+", "A & B, Inc.", "+"),
            ("Beta+@", "Beta+", "@"),
        ] {
            let result = strip_footnote_marks(raw);
            assert_eq!(result.raw, raw);
            assert_eq!(result.normalized, expected, "{raw}");
            assert_eq!(result.removed.as_deref(), Some(removed), "{raw}");
        }
        for raw in ["Beta+", "Disney+", "Beta++", "Acme Holdings+", "A & B, LLC"] {
            assert_eq!(strip_footnote_marks(raw).normalized, raw, "{raw}");
        }
    }

    #[test]
    fn strips_complete_bare_debt_tails_after_a_legal_form() {
        for (raw, issuer, tail) in [
            (
                "Anaplan, Inc. Fourth Amendment Term Loan",
                "Anaplan, Inc.",
                "Fourth Amendment Term Loan",
            ),
            (
                "Vortex Companies, LLC Amendment No. 4 Incremental Delay Draw Term Loan",
                "Vortex Companies, LLC",
                "Amendment No. 4 Incremental Delay Draw Term Loan",
            ),
            (
                "Florida Food Products, LLC First Lien, Term Loan A",
                "Florida Food Products, LLC",
                "First Lien, Term Loan A",
            ),
            (
                "DYNAMIC COMMUNITIES, LLC, First Lien - Term Loan A",
                "DYNAMIC COMMUNITIES, LLC",
                "First Lien - Term Loan A",
            ),
            (
                "Tank Holding Corp Revolver",
                "Tank Holding Corp",
                "Revolver",
            ),
            (
                "Accelya Lux Finco S.A.R.L.\u{a0}Delayed Draw Term Loan",
                "Accelya Lux Finco S.A.R.L.",
                "Delayed Draw Term Loan",
            ),
        ] {
            let result = strip_security_tail(raw);
            assert_eq!(result.raw, raw);
            assert_eq!(result.normalized, issuer, "{raw}");
            assert_eq!(result.removed.as_deref(), Some(tail), "{raw}");
        }
        for raw in [
            "Last Out Delayed Draw Term Loan",
            "Blue Owl Credit Income Corp.",
            "Acme Holdings Revolver",
            "Acme LLC Class A",
            "Acme LLC Second Lien",
            "Acme LLC and Partner Term Loan",
            "Acme LLC Term Loan Management",
        ] {
            assert_eq!(strip_security_tail(raw).normalized, raw, "{raw}");
        }
    }

    #[test]
    fn leaves_meaningful_name_tails_and_unseparated_words_alone() {
        for raw in [
            "LD II Sub III, LLC",
            "Series 2021-1 Trust",
            "Warrants Capital Partners LLC",
            "Coca-Cola - Refreshments USA Inc",
            "Acme Fund III",
            "Acme - Class A",
            "Acme - Series B",
        ] {
            let result = strip_security_tail(raw);
            assert_eq!(result.normalized, raw, "{raw}");
            assert!(result.step.is_none(), "{raw}");
        }
    }
}
