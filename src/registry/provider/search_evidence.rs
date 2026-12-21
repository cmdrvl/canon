//! Match verified search receipts to filing observations without editing the filing.

use super::search::{SearchOptions, search};
use crate::distribution::cache::{ContentCache, sha256_digest};
use crate::namekit::{legal_suffix::legal_suffix_entries, normalize::fold_initialisms};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    error::Error,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
};

const CHANNEL: &str = "openfigi_v3_search";
const LINEAGE: &str = "openfigi:v3/search";
// ISO 4217 Maintenance Agency, List One, 2026-09-17.
const CURRENCIES: &str = "\
AED AFN ALL AMD AOA ARS AUD AWG AZN BAM BBD BDT BHD BIF BMD BND BOB BOV BRL BSD BTN BWP
BYN BZD CAD CDF CHE CHF CHW CLF CLP CNY COP COU CRC CUP CVE CZK DJF DKK DOP DZD EGP ERN
ETB EUR FJD FKP GBP GEL GHS GIP GMD GNF GTQ GYD HKD HNL HTG HUF IDR ILS INR IQD IRR ISK
JMD JOD JPY KES KGS KHR KMF KPW KRW KWD KYD KZT LAK LBP LKR LRD LSL LYD MAD MDL MGA MKD
MMK MNT MOP MRU MUR MVR MWK MXN MXV MYR MZN NAD NGN NIO NOK NPR NZD OMR PAB PEN PGK PHP
PKR PLN PYG QAR RON RSD RUB RWF SAR SBD SCR SDG SEK SGD SHP SLE SOS SRD SSP STN SVC SYP
SZL THB TJS TMT TND TOP TRY TTD TWD TZS UAH UGX USD USN UYI UYU UYW UZS VED VES VND VUV
WST XAD XAF XAG XAU XBA XBB XBC XBD XCD XCG XDR XOF XPD XPF XPT XSU XTS XUA XXX YER ZAR
ZMW ZWG";

const TIERS: &[&str] = &[
    "HOLDCO",
    "OPCO",
    "BIDCO",
    "PARENT",
    "SPV",
    "HOLDINGS",
    "ACQUISITION",
    "SUBSIDIARY",
    "INTERMEDIATE",
];

#[derive(Deserialize)]
struct Filing {
    obs_id: String,
    entity_type: String,
    surface: String,
    #[serde(default)]
    attrs: FilingAttrs,
    #[serde(default)]
    keys: BTreeMap<String, Value>,
}

#[derive(Default, Deserialize)]
struct FilingAttrs {
    issuer: Option<String>,
    openfigi_query: Option<String>,
    currency: Option<String>,
    seniority: Option<String>,
    subtype: Option<String>,
    maturity: Option<String>,
}

impl Filing {
    fn issuer(&self) -> &str {
        self.attrs.issuer.as_deref().unwrap_or(&self.surface)
    }

    fn query(&self) -> &str {
        self.attrs
            .openfigi_query
            .as_deref()
            .unwrap_or(self.issuer())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    #[serde(rename = "version")]
    _version: ProfileVersion,
    #[serde(default)]
    subtype_aliases: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    distinct_subtypes: Vec<String>,
    #[serde(default = "default_subtype_fields")]
    subtype_fields: Vec<SubtypeField>,
    #[serde(default)]
    descriptor_subtypes: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    seniority_tokens: Vec<String>,
    #[serde(default)]
    currency_by_security_type: BTreeMap<String, String>,
    #[serde(default = "default_date_fields")]
    maturity_fields: Vec<DateField>,
    #[serde(default)]
    issuer_aliases: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    ticker_prefixes: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    issuer_tier_equivalences: Vec<Vec<String>>,
    #[serde(default)]
    allow_deal_headers: bool,
    #[serde(default)]
    prefer_proven_matches: bool,
    #[serde(default)]
    corroborate_sibling_tickers: bool,
    #[serde(default)]
    allow_clipped_issuer_tiers: bool,
    #[serde(default)]
    word_boundary_truncation_limit: Option<usize>,
    #[serde(default)]
    month_boundary_days: u8,
    #[serde(default = "default_promotion")]
    promotion: Vec<Precision>,
}

#[derive(Deserialize)]
enum ProfileVersion {
    #[serde(rename = "canon.openfigi.match_profile.v1")]
    V1,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum SubtypeField {
    SecurityType,
    SecurityType2,
    SecurityDescription,
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum DateField {
    Ticker,
    SecurityDescription,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Precision {
    ExactDay,
    ExactMonthYear,
    #[serde(rename = "day_within_4d")]
    DayWithin4d,
    SameMonthYear,
    MonthEndRounding,
    MonthBoundary,
}

fn default_subtype_fields() -> Vec<SubtypeField> {
    vec![
        SubtypeField::SecurityType,
        SubtypeField::SecurityType2,
        SubtypeField::SecurityDescription,
    ]
}

fn default_date_fields() -> Vec<DateField> {
    vec![DateField::Ticker, DateField::SecurityDescription]
}

fn default_promotion() -> Vec<Precision> {
    vec![Precision::ExactDay, Precision::ExactMonthYear]
}

impl Profile {
    fn validate(&self) -> Result<(), Box<dyn Error>> {
        if self.month_boundary_days > 3
            || self.subtype_fields.is_empty()
            || self.maturity_fields.is_empty()
        {
            return Err(
                "OpenFIGI profile requires extraction fields and a 0–3 day month boundary".into(),
            );
        }
        if self.promotion.contains(&Precision::MonthBoundary) {
            return Err("OpenFIGI cross-month dates can only corroborate a match".into());
        }
        if self
            .word_boundary_truncation_limit
            .is_some_and(|limit| limit < 12)
        {
            return Err("OpenFIGI word_boundary_truncation_limit must be at least 12".into());
        }
        let mut tokens = BTreeSet::new();
        for token in &self.seniority_tokens {
            if token.is_empty()
                || !token.bytes().all(|b| b.is_ascii_alphanumeric())
                || !tokens.insert(token.to_ascii_uppercase())
            {
                return Err(
                    "OpenFIGI seniority_tokens must be distinct alphanumeric tokens".into(),
                );
            }
        }
        let mut types = BTreeSet::new();
        for (kind, currency) in &self.currency_by_security_type {
            if kind.trim().is_empty()
                || !types.insert(kind.trim().to_ascii_uppercase())
                || !iso_currency(currency)
            {
                return Err("OpenFIGI currency_by_security_type requires distinct nonblank security types and uppercase ISO currency codes".into());
            }
        }
        let mut tiers = BTreeSet::new();
        for group in &self.issuer_tier_equivalences {
            if group.len() < 2
                || group.iter().any(|tier| {
                    let tier = normalized(tier);
                    !TIERS.contains(&tier.as_str()) || !tiers.insert(tier)
                })
            {
                return Err(
                    "OpenFIGI issuer tier equivalences must be disjoint groups of protected tiers"
                        .into(),
                );
            }
        }
        let mut names = BTreeMap::new();
        for (issuer, aliases) in &self.issuer_aliases {
            let issuer = issuer_name(issuer, self);
            for value in aliases {
                let alias = issuer_name(value, self);
                if alias.is_empty()
                    || issuer.is_empty()
                    || names
                        .insert(alias, issuer.clone())
                        .is_some_and(|prior| prior != issuer)
                {
                    return Err("OpenFIGI issuer aliases must name a single declared issuer".into());
                }
            }
        }
        let mut prefixes = BTreeMap::new();
        for (issuer, values) in &self.ticker_prefixes {
            let issuer = issuer_name(issuer, self);
            for value in values {
                let prefix = normalized(value);
                if prefix.is_empty()
                    || issuer.is_empty()
                    || prefixes
                        .insert(prefix, issuer.clone())
                        .is_some_and(|prior| prior != issuer)
                {
                    return Err(
                        "OpenFIGI ticker prefixes must identify a single declared issuer".into(),
                    );
                }
            }
        }
        let mut distinct = BTreeSet::new();
        for value in &self.distinct_subtypes {
            let value = normalized(value);
            if value.is_empty() || !distinct.insert(value) {
                return Err("OpenFIGI distinct_subtypes must be nonblank and unique".into());
            }
        }
        let mut canonical_names = BTreeSet::new();
        let mut subtypes = BTreeMap::new();
        for (canonical, aliases) in &self.subtype_aliases {
            let canonical = normalized(canonical);
            if canonical.is_empty() || !canonical_names.insert(canonical.clone()) {
                return Err("OpenFIGI canonical subtype names must be nonblank and unique".into());
            }
            for alias in aliases {
                let alias = normalized(alias);
                if alias.is_empty()
                    || (distinct.contains(&alias) && alias != canonical)
                    || subtypes
                        .insert(alias, canonical.clone())
                        .is_some_and(|prior| prior != canonical)
                {
                    return Err("OpenFIGI subtype aliases must be nonblank and cannot merge declared distinct subtypes".into());
                }
            }
        }
        if canonical_names
            .iter()
            .any(|name| subtypes.get(name).is_some_and(|target| target != name))
        {
            return Err(
                "OpenFIGI canonical subtype names cannot be aliases of another subtype".into(),
            );
        }
        for (canonical, tokens) in &self.descriptor_subtypes {
            if canonical.trim().is_empty()
                || tokens.iter().any(|token| {
                    let token = normalized(token);
                    token.is_empty()
                        || (distinct.contains(&token)
                            && self.subtype(&token) != self.subtype(canonical))
                })
            {
                return Err("OpenFIGI descriptor subtype tokens must be nonblank and cannot merge declared distinct subtypes".into());
            }
        }
        Ok(())
    }

    fn subtype(&self, value: &str) -> String {
        let value = normalized(value);
        self.subtype_aliases
            .iter()
            .find(|(_, aliases)| aliases.iter().any(|alias| normalized(alias) == value))
            .map_or(value, |(canonical, _)| normalized(canonical))
    }

    fn is_distinct_subtype(&self, value: &str) -> bool {
        self.distinct_subtypes
            .iter()
            .any(|entry| normalized(entry) == value)
    }

    fn tier(&self, value: &str) -> String {
        self.issuer_tier_equivalences
            .iter()
            .find(|group| group.iter().any(|tier| normalized(tier) == value))
            .and_then(|group| group.first())
            .map_or_else(|| value.to_string(), |tier| normalized(tier))
    }
}

#[derive(Deserialize)]
struct SearchOutput {
    candidate_sets: Vec<CandidateSet>,
}

#[derive(Deserialize)]
struct CandidateSet {
    query: String,
    request_sha256: String,
    filters: BTreeMap<String, Value>,
    truncated: bool,
    page_receipts: Vec<Page>,
    candidates: Vec<Candidate>,
}

#[derive(Deserialize, Serialize)]
struct Page {
    queried_utc: String,
    response_sha256: String,
}

struct VerifiedPage<'a> {
    receipt: &'a Page,
    content_hash: &'a str,
}

#[derive(Deserialize)]
struct Candidate {
    page: usize,
    record: Instrument,
}

#[derive(Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Instrument {
    figi: String,
    #[serde(rename = "compositeFIGI")]
    composite_figi: Option<String>,
    name: Option<String>,
    ticker: Option<String>,
    security_type: Option<String>,
    security_type2: Option<String>,
    security_description: Option<String>,
    market_sector: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct SearchEvidenceReport {
    version: &'static str,
    matches: Vec<Value>,
    pub(crate) observations: Vec<Value>,
    pub(crate) evidence: Vec<Value>,
}

pub(crate) fn search_evidence(
    observation_path: &Path,
    profile_path: &Path,
    cache: &Path,
    options: &SearchOptions,
) -> Result<SearchEvidenceReport, Box<dyn Error>> {
    let profile_bytes = fs::read(profile_path)?;
    let profile: Profile = serde_yaml::from_slice(&profile_bytes)?;
    profile.validate()?;
    let profile_sha256 = sha256_digest(&profile_bytes);
    let filings = read_filings(observation_path)?;
    let queries = filings
        .values()
        .map(|filing| filing.query().to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let output: SearchOutput = serde_json::from_value(search(&queries, options, cache, true)?)?;
    let sets = output
        .candidate_sets
        .iter()
        .map(|set| (set.query.as_str(), set))
        .collect::<BTreeMap<_, _>>();
    let mut matches = Vec::new();
    let mut observations = BTreeMap::new();
    let mut evidence = Vec::new();
    let response_cache = ContentCache::read_only(cache);
    let mut response_hashes = BTreeMap::new();
    for filing in filings.values() {
        let set = sets
            .get(filing.query())
            .ok_or("Missing replayed OpenFIGI query")?;
        let outcome = evaluate_set(filing, set, &profile)?;
        if let Some((candidate, precision)) = outcome.selected {
            let page = set
                .page_receipts
                .get(candidate.page - 1)
                .ok_or("Missing OpenFIGI page receipt")?;
            // Session provenance uses BLAKE3; the provider receipt still pins SHA-256.
            let content_hash = match response_hashes.entry(page.response_sha256.as_str()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let raw = response_cache
                        .get_blob(&page.response_sha256)?
                        .ok_or("OpenFIGI cache receipt references a missing response")?;
                    entry.insert(crate::registry::hash_bytes(&raw))
                }
            };
            let (obs_id, observation, mut assertion) = session_rows(
                filing,
                set,
                candidate,
                VerifiedPage {
                    receipt: page,
                    content_hash,
                },
                precision,
                outcome.keyed,
                &profile_sha256,
            )?;
            if let Some(sibling) = outcome.issuer_sibling {
                let receipt = set
                    .page_receipts
                    .get(sibling.page - 1)
                    .ok_or("Missing OpenFIGI sibling page receipt")?;
                assertion["basis"]["issuer_sibling"] = json!({
                    "figi": sibling.record.figi,
                    "name": sibling.record.name,
                    "ticker": sibling.record.ticker,
                    "page": sibling.page,
                    "response_sha256": receipt.response_sha256,
                    "queried_utc": receipt.queried_utc,
                });
            }
            if let Some(seniority) = &filing.attrs.seniority {
                assertion["basis"]["seniority"] = json!(seniority);
            }
            if !outcome.keyed
                && let Some(currency) = currency_hint(&candidate.record, set, &profile)
            {
                assertion["basis"]["currency_by_security_type"] = json!(currency);
            }
            observations.insert(obs_id, observation);
            evidence.push(assertion);
        }
        matches.push(json!({
            "obs_id": filing.obs_id,
            "query": set.query,
            "request_sha256": set.request_sha256,
            "profile_sha256": profile_sha256,
            "filters": set.filters,
            "truncated": set.truncated,
            "status": outcome.status,
            "candidates": outcome.diagnostics,
        }));
    }
    Ok(SearchEvidenceReport {
        version: "canon.openfigi.search_evidence.v1",
        matches,
        observations: observations.into_values().collect(),
        evidence,
    })
}

fn read_filings(path: &Path) -> Result<BTreeMap<String, Filing>, Box<dyn Error>> {
    let mut filings = BTreeMap::new();
    for (index, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let mut filing: Filing = serde_json::from_str(&line).map_err(|error| {
            format!("Invalid filing observation at line {}: {error}", index + 1)
        })?;
        filing.obs_id = filing.obs_id.trim_ascii().to_string();
        filing.entity_type = filing.entity_type.trim_ascii().to_string();
        filing.surface = filing.surface.trim_ascii().to_string();
        for value in [&mut filing.attrs.issuer, &mut filing.attrs.openfigi_query]
            .into_iter()
            .flatten()
        {
            *value = value.trim_ascii().to_string();
        }
        if filing.obs_id.is_empty()
            || filing.obs_id.starts_with("openfigi:")
            || filing.entity_type.is_empty()
            || filing.surface.is_empty()
            || filing.issuer().is_empty()
            || filing.query().is_empty()
        {
            return Err(format!(
                "Blank required field or reserved observation ID at filing line {}",
                index + 1
            )
            .into());
        }
        if filings.insert(filing.obs_id.clone(), filing).is_some() {
            return Err(format!("Duplicate filing observation ID at line {}", index + 1).into());
        }
    }
    Ok(filings)
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Rejected,
    Review,
    Corroboration,
    Exact,
}

struct Assessment {
    verdict: Verdict,
    reason: &'static str,
    precision: Option<Precision>,
}

impl Assessment {
    fn rejected(reason: &'static str) -> Self {
        Self {
            verdict: Verdict::Rejected,
            reason,
            precision: None,
        }
    }

    fn review(reason: &'static str) -> Self {
        Self {
            verdict: Verdict::Review,
            reason,
            precision: None,
        }
    }
}

struct Outcome<'a> {
    selected: Option<(&'a Candidate, Precision)>,
    issuer_sibling: Option<&'a Candidate>,
    keyed: bool,
    status: &'static str,
    diagnostics: Vec<Value>,
}

fn evaluate_set<'a>(
    filing: &Filing,
    set: &'a CandidateSet,
    profile: &Profile,
) -> Result<Outcome<'a>, Box<dyn Error>> {
    let siblings = sibling_issuers(filing.issuer(), set, profile);
    let mut diagnostics = Vec::new();
    let mut plausible = BTreeMap::new();
    let mut variants = BTreeMap::new();
    let mut inconsistent = BTreeSet::new();
    for candidate in &set.candidates {
        let record = &candidate.record;
        let page = set
            .page_receipts
            .get(candidate.page - 1)
            .ok_or("Missing OpenFIGI page receipt")?;
        let (assessment, sibling) = if record.is_header() && !profile.allow_deal_headers {
            (Assessment::rejected("deal_header"), None)
        } else {
            let issuer = issuer_agrees(filing.issuer(), record, profile);
            let sibling = if issuer.is_none() && issuer_missing(record) {
                ticker_head(record).and_then(|head| siblings.get(head).copied().flatten())
            } else {
                None
            };
            (
                assess(
                    filing,
                    record,
                    set,
                    profile,
                    issuer.or(sibling.map(|_| true)),
                ),
                sibling,
            )
        };
        diagnostics.push(json!({
            "page": candidate.page, "record": record, "response_sha256": page.response_sha256,
            "queried_utc": page.queried_utc, "verdict": assessment.verdict,
            "reason": assessment.reason, "match_precision": assessment.precision,
        }));
        let id = (&record.figi, &record.composite_figi);
        if variants
            .insert(id, record)
            .is_some_and(|prior| prior != record)
        {
            inconsistent.insert(id);
        }
        if !matches!(assessment.verdict, Verdict::Rejected) {
            plausible
                .entry(id)
                .or_insert((candidate, assessment, sibling));
        }
    }
    if profile.prefer_proven_matches
        && plausible
            .values()
            .filter(|(_, a, _)| !matches!(a.verdict, Verdict::Review))
            .count()
            == 1
        && plausible
            .values()
            .any(|(_, a, _)| matches!(a.verdict, Verdict::Exact))
    {
        // Only missing data can be set aside. A candidate with a clipped
        // tier, contradictory variants or another unresolved signal can compete.
        plausible.retain(|id, (candidate, a, _)| {
            inconsistent.contains(id)
                || !matches!(a.verdict, Verdict::Review)
                || !(a.reason == "issuer_unproven"
                    && issuer_missing(&candidate.record)
                    && matches!(
                        assess(filing, &candidate.record, set, profile, Some(true)).verdict,
                        Verdict::Exact
                    )
                    || a.reason == "maturity_unproven"
                        && !provider_has_date_token(&candidate.record, profile))
        });
    }
    let (status, selected, keyed, issuer_sibling) = if set.truncated {
        ("incomplete_pagination", None, false, None)
    } else if plausible.len() > 1 || plausible.keys().any(|id| inconsistent.contains(id)) {
        ("ambiguous", None, false, None)
    } else if let Some((candidate, assessment, sibling)) = plausible.into_values().next() {
        match assessment.precision {
            Some(precision) if matches!(assessment.verdict, Verdict::Exact) => {
                ("matched", Some((candidate, precision)), true, sibling)
            }
            Some(precision) => ("review", Some((candidate, precision)), false, sibling),
            None => ("review", None, false, None),
        }
    } else {
        ("no_match", None, false, None)
    };
    Ok(Outcome {
        issuer_sibling,
        selected,
        keyed,
        status,
        diagnostics,
    })
}

impl Instrument {
    fn is_header(&self) -> bool {
        [&self.security_type, &self.security_type2]
            .into_iter()
            .all(|kind| kind.as_deref().is_none_or(|s| s.trim().is_empty()))
    }
}

fn assess(
    filing: &Filing,
    record: &Instrument,
    set: &CandidateSet,
    profile: &Profile,
    issuer: Option<bool>,
) -> Assessment {
    if sector_conflicts(record, set) {
        return Assessment::rejected("sector_mismatch");
    }
    if !valid_figi(&record.figi)
        || record
            .composite_figi
            .as_deref()
            .is_some_and(|id| !valid_figi(id))
    {
        return Assessment::review("invalid_figi");
    }
    for (key, value) in [
        ("figi", Some(record.figi.as_str())),
        ("composite_figi", record.composite_figi.as_deref()),
    ] {
        if filing
            .keys
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .zip(value)
            .is_some_and(|(filing, provider)| filing != provider)
        {
            return Assessment::rejected("existing_key_mismatch");
        }
    }
    if issuer == Some(false) {
        return Assessment::rejected("issuer_mismatch");
    }
    let currency = currency_agrees(filing.attrs.currency.as_deref(), record, set);
    if currency == Some(false) {
        return Assessment::rejected("currency_mismatch");
    }
    let inferred = currency.is_none()
        && currency_hint(record, set, profile)
            .zip(filing.attrs.currency.as_deref())
            .is_some_and(|(hint, expected)| hint.eq_ignore_ascii_case(expected.trim()));
    let seniority = filing
        .attrs
        .seniority
        .as_deref()
        .map_or(Some(true), |expected| {
            seniority_agrees(expected, record, profile)
        });
    if seniority == Some(false) {
        return Assessment::rejected("seniority_mismatch");
    }
    let subtype = subtype_agrees(filing.attrs.subtype.as_deref(), record, profile);
    if subtype == Some(false) {
        return Assessment::rejected("subtype_mismatch");
    }
    let filing_maturity = filing.attrs.maturity.as_deref().and_then(filing_date);
    let provider_maturity = provider_date(record, profile);
    if filing_maturity.is_some()
        && provider_maturity.is_none()
        && record.ticker.as_deref().is_some_and(|ticker| {
            ticker
                .split_ascii_whitespace()
                .skip(1)
                .any(|word| word.eq_ignore_ascii_case("PERP"))
        })
        && !provider_has_date_token(record, profile)
    {
        return Assessment::rejected("maturity_mismatch");
    }
    let maturity = match (filing_maturity, provider_maturity) {
        (Some(filing), Some(provider)) => match precision(filing, provider, profile) {
            Some(value) => Some(value),
            None => return Assessment::rejected("maturity_mismatch"),
        },
        _ => None,
    };
    for (signal, reason) in [
        (issuer, "issuer_unproven"),
        (currency.or(inferred.then_some(true)), "currency_unproven"),
        (subtype, "subtype_unproven"),
        (seniority, "seniority_unproven"),
    ] {
        if signal.is_none() {
            return Assessment::review(reason);
        }
    }
    let Some(precision) = maturity else {
        return Assessment::review("maturity_unproven");
    };
    // A profile can suggest a currency but cannot supply provider evidence.
    if inferred {
        return Assessment {
            verdict: Verdict::Corroboration,
            reason: "currency_inferred_from_security_type",
            precision: Some(precision),
        };
    }
    let exact = profile.promotion.contains(&precision)
        && filing_maturity
            .zip(provider_maturity)
            .is_some_and(|(filing, provider)| {
                let (FilingDate::Day(date) | FilingDate::Month(date)) = filing;
                same_month(date, provider)
            });
    Assessment {
        verdict: if exact {
            Verdict::Exact
        } else {
            Verdict::Corroboration
        },
        reason: match (exact, precision) {
            (true, Precision::ExactDay | Precision::ExactMonthYear) => "explicit_agreement",
            (true, _) => "profile_maturity_agreement",
            (false, _) => "corroboration_only",
        },
        precision: Some(precision),
    }
}

fn valid_figi(value: &str) -> bool {
    value.len() == 12
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

fn normalized(value: &str) -> String {
    value
        .split(|ch: char| !ch.is_alphanumeric() && ch != '&')
        .filter(|token| !token.is_empty())
        .map(str::to_uppercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn issuer_text(value: &str) -> String {
    let folded = fold_initialisms(value);
    let value = folded.as_deref().unwrap_or(value);
    // A period inside a domain is omitted on the provider tape. Never
    // join arbitrary words across punctuation (especially an issuer tier).
    let upper = value.to_uppercase();
    if !upper.contains(['.', '\'', '’']) {
        return normalized(&upper);
    }
    let mut folded = String::with_capacity(upper.len());
    for (index, ch) in upper.char_indices() {
        if matches!(ch, '\'' | '’') {
            let left = &upper[..index];
            let right = &upper[index + ch.len_utf8()..];
            if left.ends_with(char::is_alphabetic)
                && right.starts_with(char::is_alphabetic)
                && !left
                    .rsplit(|c: char| !c.is_alphanumeric())
                    .next()
                    .is_some_and(truncation_tier)
                && !right
                    .split(|c: char| !c.is_alphanumeric())
                    .next()
                    .is_some_and(truncation_tier)
            {
                continue;
            }
        }
        if ch == '.' && folded.ends_with(char::is_alphabetic) {
            let tail = upper[index + 1..]
                .split(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or_default();
            if matches!(tail, "COM" | "NET" | "ORG") {
                continue;
            }
        }
        folded.push(ch);
    }
    normalized(&folded)
}

fn legal_form(token: &str) -> Option<&'static str> {
    legal_suffix_entries()
        .iter()
        .find(|form| {
            !form.protected_token && form.term.trim_end_matches('.').eq_ignore_ascii_case(token)
        })
        .map(|form| form.normalized_term)
}

fn issuer_name(value: &str, profile: &Profile) -> String {
    let text = issuer_text(value);
    let mut tokens = text
        .trim_end_matches(" LIMITED PARTNERSHIP")
        .split_whitespace()
        .map(|token| match token {
            "HOLDING" => profile.tier("HOLDINGS"),
            token if TIERS.contains(&token) => profile.tier(token),
            _ => token.to_string(),
        })
        .collect::<Vec<_>>();
    // Only normalize suffixes. "Company" in a trading name stays literal.
    for last in tokens.iter_mut().rev() {
        let Some(form) = legal_form(last) else {
            break;
        };
        *last = form.to_uppercase();
    }
    tokens.join(" ")
}

fn issuer_agrees(issuer: &str, record: &Instrument, profile: &Profile) -> Option<bool> {
    let expected = issuer_name(issuer, profile);
    if expected.is_empty() {
        return None;
    }
    let aliases = profile
        .issuer_aliases
        .iter()
        .filter(|(name, _)| issuer_name(name, profile) == expected)
        .flat_map(|(_, aliases)| aliases.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let tiers = |name: &str| {
        name.split_whitespace()
            .filter(|token| TIERS.contains(token))
            .map(str::to_string)
            .collect::<BTreeSet<_>>()
    };
    let expected_tiers = tiers(&expected);
    if let Some(name) = record
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    {
        let candidate = issuer_name(name, profile);
        let candidate_tiers = tiers(&candidate);
        if candidate_tiers.is_empty()
            && !expected_tiers.is_empty()
            && aliases
                .iter()
                .any(|alias| issuer_name(alias, profile) == candidate)
            && ticker_corroborates(&expected, record, profile)
        {
            return Some(true);
        }
        let allowed = std::iter::once(issuer)
            .chain(aliases)
            .filter(|name| tiers(&issuer_name(name, profile)) == expected_tiers);
        let prefix = issuer_text(name);
        let mut clipped = false;
        for value in allowed {
            let full = issuer_name(value, profile);
            let omitted_suffix = full.rsplit_once(' ').is_some_and(|(base, last)| {
                base == candidate && legal_form(last).is_some() && candidate_tiers == expected_tiers
            });
            if full == candidate || omitted_suffix {
                return Some(true);
            }
            // Provider truncation happens after punctuation folding. Measure
            // characters before legal-form abbreviation (a cut can split it).
            let text = issuer_text(value);
            if candidate_tiers == expected_tiers
                && profile
                    .word_boundary_truncation_limit
                    .is_some_and(|limit| matches_word_boundary_truncation(&text, &prefix, limit))
                && truncation_tiers(&candidate) == truncation_tiers(&expected)
            {
                return Some(true);
            }
            if (22..=26).contains(&prefix.chars().count()) && text.starts_with(&prefix) {
                let clipped_token = clipped_tier(&text, &prefix);
                if candidate_tiers == expected_tiers && clipped_token.is_none() {
                    return Some(true);
                }
                if profile.allow_clipped_issuer_tiers
                    && value == issuer
                    && let Some(tier) = clipped_token
                {
                    let mut tiers_with_completion = candidate_tiers.clone();
                    tiers_with_completion.insert(profile.tier(&tier));
                    if tiers_with_completion == expected_tiers {
                        return Some(true);
                    }
                }
                clipped = true;
            }
        }
        // A clipped token may hide an issuer tier, so the result stays in review.
        return (!clipped).then_some(false);
    }
    ticker_corroborates(&expected, record, profile).then_some(true)
}

fn truncation_tier(word: &str) -> bool {
    TIERS.contains(&word)
        || matches!(
            word,
            "HOLDING" | "MIDCO" | "TOPCO" | "BUYER" | "PURCHASER" | "FINANCE"
        )
}

fn truncation_tiers(name: &str) -> BTreeSet<&str> {
    name.split_whitespace()
        .filter(|word| truncation_tier(word))
        .collect()
}

fn matches_word_boundary_truncation(text: &str, prefix: &str, limit: usize) -> bool {
    let length = prefix.chars().count();
    if !(12..=limit).contains(&length) || !prefix.contains(' ') {
        return false;
    }
    let Some(remainder) = text
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix(' '))
    else {
        return false;
    };
    let mut dropped = remainder.split_whitespace();
    let Some(next) = dropped.next() else {
        return false;
    };
    next.chars().count() >= limit - length
        && !truncation_tier(next)
        && !dropped.any(truncation_tier)
}

fn clipped_tier(value: &str, prefix: &str) -> Option<String> {
    let head = prefix
        .rsplit(|ch: char| !ch.is_alphanumeric())
        .next()
        .unwrap_or_default();
    let tail = value[prefix.len()..]
        .split(|ch: char| !ch.is_alphanumeric())
        .next()
        .unwrap_or_default();
    if head.is_empty() || tail.is_empty() {
        return None;
    }
    let tier = format!("{head}{tail}").to_uppercase();
    if tier == "HOLDING" {
        Some("HOLDINGS".into())
    } else {
        TIERS.contains(&tier.as_str()).then_some(tier)
    }
}

fn issuer_missing(record: &Instrument) -> bool {
    record
        .name
        .as_deref()
        .is_none_or(|name| name.trim().is_empty())
}

fn sector_conflicts(record: &Instrument, set: &CandidateSet) -> bool {
    set.filters
        .get("marketSecDes")
        .and_then(Value::as_str)
        .zip(record.market_sector.as_deref())
        .is_some_and(|(expected, actual)| !expected.eq_ignore_ascii_case(actual))
}

fn ticker_head(record: &Instrument) -> Option<&str> {
    let head = record.ticker.as_deref()?.split_ascii_whitespace().next()?;
    (head.bytes().any(|byte| byte.is_ascii_uppercase())
        && head
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()))
    .then_some(head)
}

fn sibling_issuers<'a>(
    issuer: &str,
    set: &'a CandidateSet,
    profile: &Profile,
) -> BTreeMap<&'a str, Option<&'a Candidate>> {
    let mut siblings = BTreeMap::new();
    if set.truncated || !profile.corroborate_sibling_tickers {
        return siblings;
    }
    for candidate in &set.candidates {
        let record = &candidate.record;
        if issuer_missing(record) {
            continue;
        }
        let Some(head) = ticker_head(record) else {
            continue;
        };
        let witness = (!record.is_header()
            && valid_figi(&record.figi)
            && !sector_conflicts(record, set)
            && issuer_agrees(issuer, record, profile) == Some(true))
        .then_some(candidate);
        // One conflicting or unproven named record makes the prefix unusable.
        siblings
            .entry(head)
            .and_modify(|prior| {
                if witness.is_none() {
                    *prior = None;
                }
            })
            .or_insert(witness);
    }
    siblings
}

fn ticker_corroborates(issuer: &str, record: &Instrument, profile: &Profile) -> bool {
    let ticker = normalized(record.ticker.as_deref().unwrap_or_default());
    profile
        .ticker_prefixes
        .iter()
        .filter(|(name, _)| issuer_name(name, profile) == issuer)
        .flat_map(|(_, prefixes)| prefixes)
        .any(|prefix| {
            let prefix = normalized(prefix);
            !prefix.is_empty()
                && (ticker == prefix
                    || ticker
                        .strip_prefix(&prefix)
                        .is_some_and(|tail| tail.starts_with(' ')))
        })
}

fn iso_currency(value: &str) -> bool {
    value.len() == 3
        && value != "XXX"
        && CURRENCIES
            .split_ascii_whitespace()
            .any(|code| code == value)
}

fn seniority_agrees(expected: &str, record: &Instrument, profile: &Profile) -> Option<bool> {
    let expected = expected.trim().to_ascii_uppercase();
    let declared = |word: &str| {
        profile
            .seniority_tokens
            .iter()
            .any(|t| t.eq_ignore_ascii_case(word))
    };
    if !declared(&expected) {
        return None;
    }
    let description = normalized(record.security_description.as_deref()?);
    let mut matches = description.split_whitespace().filter(|word| declared(word));
    let first = matches.next()?;
    matches
        .all(|word| word == first)
        .then_some(first == expected)
}

fn currency_hint<'a>(
    record: &Instrument,
    set: &CandidateSet,
    profile: &'a Profile,
) -> Option<&'a str> {
    if profile.currency_by_security_type.is_empty()
        || set
            .filters
            .get("currency")
            .and_then(Value::as_str)
            .is_some()
        || record
            .security_description
            .as_deref()
            .unwrap_or_default()
            .split(|ch: char| !ch.is_ascii_alphanumeric())
            .any(iso_currency)
    {
        return None;
    }
    let kind = record.security_type.as_deref()?.trim();
    profile
        .currency_by_security_type
        .iter()
        .find(|(name, _)| name.trim().eq_ignore_ascii_case(kind))
        .map(|(_, currency)| currency.as_str())
}

fn currency_agrees(
    expected: Option<&str>,
    record: &Instrument,
    set: &CandidateSet,
) -> Option<bool> {
    let expected = expected?.trim().to_ascii_uppercase();
    if !iso_currency(&expected) {
        return None;
    }
    let mut codes = record
        .security_description
        .as_deref()
        .unwrap_or_default()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|token| iso_currency(token))
        .peekable();
    let filter = set.filters.get("currency").and_then(Value::as_str);
    if filter.is_none() && codes.peek().is_none() {
        return None;
    }
    Some(
        filter.is_none_or(|value| value.eq_ignore_ascii_case(&expected))
            && codes.all(|code| code == expected),
    )
}

fn subtype_agrees(expected: Option<&str>, record: &Instrument, profile: &Profile) -> Option<bool> {
    let expected = profile.subtype(expected?);
    if expected.is_empty() {
        return None;
    }
    let description = format!(
        " {} ",
        normalized(record.security_description.as_deref().unwrap_or_default())
    );
    let mut actual: Option<(String, SubtypeField)> = None;
    for field in &profile.subtype_fields {
        let found = match field {
            SubtypeField::SecurityType => record
                .security_type
                .as_deref()
                .map(|value| profile.subtype(value)),
            SubtypeField::SecurityType2 => record
                .security_type2
                .as_deref()
                .map(|value| profile.subtype(value)),
            SubtypeField::SecurityDescription => {
                let hits = profile
                    .descriptor_subtypes
                    .iter()
                    .filter(|(_, tokens)| {
                        tokens
                            .iter()
                            .any(|token| description.contains(&format!(" {} ", normalized(token))))
                    })
                    .map(|(value, _)| profile.subtype(value))
                    .collect::<BTreeSet<_>>();
                if hits.len() > 1 {
                    return None;
                }
                hits.into_iter().next()
            }
        };
        let Some(found) = found.filter(|value| !value.is_empty()) else {
            continue;
        };
        if let Some((prior, prior_field)) = &actual {
            if prior != &found
                && (matches!(field, SubtypeField::SecurityDescription)
                    || matches!(prior_field, SubtypeField::SecurityDescription)
                    || profile.is_distinct_subtype(prior) && profile.is_distinct_subtype(&found))
            {
                return None;
            }
        } else {
            actual = Some((found, *field));
        }
    }
    actual.map(|(actual, _)| actual == expected)
}

#[derive(Clone, Copy)]
enum FilingDate {
    Day(NaiveDate),
    Month(NaiveDate),
}

fn filing_date(value: &str) -> Option<FilingDate> {
    let value = value.trim();
    match value.len() {
        10 => {
            let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
            ((1990..=2099).contains(&date.year()) && date.format("%Y-%m-%d").to_string() == value)
                .then_some(FilingDate::Day(date))
        }
        7 => {
            let date = NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d").ok()?;
            ((1990..=2099).contains(&date.year()) && date.format("%Y-%m").to_string() == value)
                .then_some(FilingDate::Month(date))
        }
        _ => None,
    }
}

fn provider_date(record: &Instrument, profile: &Profile) -> Option<NaiveDate> {
    let dates = provider_date_tokens(record, profile)
        .filter_map(numeric_date)
        .collect::<BTreeSet<_>>();
    (dates.len() == 1).then(|| dates.first().copied()).flatten()
}

fn provider_has_date_token(record: &Instrument, profile: &Profile) -> bool {
    provider_date_tokens(record, profile).any(|token| token.contains('/'))
}

fn provider_date_tokens<'a>(
    record: &'a Instrument,
    profile: &'a Profile,
) -> impl Iterator<Item = &'a str> + 'a {
    profile.maturity_fields.iter().flat_map(|field| {
        let value = match field {
            DateField::Ticker => record.ticker.as_deref(),
            DateField::SecurityDescription => record.security_description.as_deref(),
        };
        value
            .unwrap_or_default()
            .split(|ch: char| !ch.is_ascii_digit() && ch != '/')
    })
}

fn numeric_date(value: &str) -> Option<NaiveDate> {
    let (month, rest) = value.split_once('/')?;
    let (day, year) = rest.split_once('/')?;
    if month.len() != 2 || day.len() != 2 || !matches!(year.len(), 2 | 4) {
        return None;
    }
    let mut number: i32 = year.parse().ok()?;
    if year.len() == 2 {
        number += if number >= 90 { 1900 } else { 2000 };
    }
    if !(1990..=2099).contains(&number) {
        return None;
    }
    NaiveDate::from_ymd_opt(number, month.parse().ok()?, day.parse().ok()?)
}

fn same_month(left: NaiveDate, right: NaiveDate) -> bool {
    left.year() == right.year() && left.month() == right.month()
}

fn precision(filing: FilingDate, provider: NaiveDate, profile: &Profile) -> Option<Precision> {
    let month_matches = |day: NaiveDate| same_month(day, provider);
    match filing {
        FilingDate::Day(day) if day == provider => Some(Precision::ExactDay),
        FilingDate::Day(day)
            if month_matches(day)
                && profile.promotion.contains(&Precision::MonthEndRounding)
                && provider
                    .succ_opt()
                    .is_some_and(|next| next.month() != provider.month()) =>
        {
            Some(Precision::MonthEndRounding)
        }
        FilingDate::Day(day) if (day - provider).num_days().abs() <= 4 => {
            if month_matches(day)
                && profile.promotion.contains(&Precision::SameMonthYear)
                && !profile.promotion.contains(&Precision::DayWithin4d)
            {
                Some(Precision::SameMonthYear)
            } else {
                Some(Precision::DayWithin4d)
            }
        }
        FilingDate::Day(day) if month_matches(day) => Some(Precision::SameMonthYear),
        FilingDate::Month(day) if month_matches(day) => Some(Precision::ExactMonthYear),
        FilingDate::Month(day) if profile.month_boundary_days > 0 => {
            let next_month = day.checked_add_months(chrono::Months::new(1))?;
            let days = if provider < day {
                (day - provider).num_days()
            } else {
                (provider - next_month).num_days() + 1
            };
            (days <= i64::from(profile.month_boundary_days)).then_some(Precision::MonthBoundary)
        }
        _ => None,
    }
}

fn session_rows(
    filing: &Filing,
    set: &CandidateSet,
    candidate: &Candidate,
    page: VerifiedPage<'_>,
    precision: Precision,
    keyed: bool,
    profile_sha256: &str,
) -> Result<(String, Value, Value), Box<dyn Error>> {
    let record = &candidate.record;
    let content_hash = page.content_hash;
    let page = page.receipt;
    let fingerprint = sha256_digest(&serde_json::to_vec(&(
        &filing.entity_type,
        record,
        &set.request_sha256,
        page,
        keyed,
    ))?);
    let obs_id = format!("openfigi:{}:{}", record.figi, fingerprint);
    let locator = format!("{}#page={}", set.request_sha256, candidate.page);
    let source = json!({
        "channel": CHANNEL, "id": LINEAGE, "lineage": LINEAGE, "locator": locator,
        "content_hash": content_hash, "response_sha256": page.response_sha256,
        "queried_utc": page.queried_utc,
    });
    let mut keys = BTreeMap::new();
    if keyed {
        keys.insert("figi", &record.figi);
        if let Some(composite) = &record.composite_figi {
            keys.insert("composite_figi", composite);
        }
    }
    let observation = json!({
        "obs_id": obs_id, "entity_type": filing.entity_type,
        "surface": format!("FIGI:{}", record.figi), "keys": keys,
        "attrs": {
            "name": record.name, "ticker": record.ticker, "security_type": record.security_type,
            "security_type2": record.security_type2, "security_description": record.security_description,
            "response_sha256": page.response_sha256, "queried_utc": page.queried_utc,
        },
        "source": source,
    });
    let shared_key = keys.iter().find(|(namespace, value)| {
        filing
            .keys
            .get(**namespace)
            .and_then(Value::as_str)
            .map(str::trim)
            == Some(value.as_str())
    });
    let mut basis = json!({
        "response_sha256": page.response_sha256, "queried_utc": page.queried_utc,
        "request_sha256": set.request_sha256, "profile_sha256": profile_sha256,
        "match_precision": precision, "figi": record.figi, "composite_figi": record.composite_figi,
        "name": record.name, "ticker": record.ticker, "securityType": record.security_type,
        "securityType2": record.security_type2, "securityDescription": record.security_description,
        "marketSector": record.market_sector, "query": set.query, "filters": set.filters,
    });
    let evidence_type = if !keyed {
        basis["corroboration_type"] = json!("attribute_agreement");
        "context_candidate"
    } else if let Some((namespace, value)) = shared_key {
        basis["namespace"] = json!(namespace);
        basis["value"] = json!(value);
        "same_key"
    } else {
        "attribute_agreement"
    };
    let assertion = json!({
        "type": evidence_type, "left": filing.obs_id, "right": obs_id, "basis": basis,
        "source": source, "asserted_by": "script:canon.openfigi_v3_search",
    });
    Ok((obs_id, observation, assertion))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(settings: &str) -> Profile {
        let profile: Profile = serde_yaml::from_str(&format!(
            "version: canon.openfigi.match_profile.v1\n{settings}"
        ))
        .unwrap();
        profile.validate().unwrap();
        profile
    }

    fn compare(filing: &str, provider: &str, profile: &Profile) -> Option<bool> {
        let record =
            serde_json::from_value(json!({"figi":"BBG01F5MDVR9","name":provider})).unwrap();
        issuer_agrees(filing, &record, profile)
    }

    #[test]
    fn folds_only_intra_word_issuer_apostrophes() {
        let profile = profile("");
        for (filing, provider) in [
            ("Sonny's Enterprises, LLC", "SONNYS ENTERPRISES LLC"),
            ("Randy’s Holdings, Inc.", "RANDYS HOLDINGS INC"),
            ("O'Reilly Automotive, Inc.", "OREILLY AUTOMOTIVE INC"),
        ] {
            assert_eq!(compare(filing, provider, &profile), Some(true), "{filing}");
        }
        assert_eq!(
            compare("Randy’s Holdings, Inc.", "RANDYS OPCO INC", &profile),
            Some(false)
        );
        assert_eq!(
            compare("Randy’s Holdings, Inc.", "RANDYS INC", &profile),
            Some(false)
        );
        for (input, expected) in [
            ("Alpha 'Beta", "ALPHA BETA"),
            ("North2'West", "NORTH2 WEST"),
            ("East’3West", "EAST 3WEST"),
            ("Alpha-'Beta", "ALPHA BETA"),
            ("Alpha’/Beta", "ALPHA BETA"),
            ("Randy'HOLDCO", "RANDY HOLDCO"),
        ] {
            assert_eq!(issuer_text(input), expected, "{input}");
        }
    }

    #[test]
    fn legacy_word_boundary_truncation_requires_overflow_and_keeps_tiers() {
        let strict = profile("");
        let legacy = profile("word_boundary_truncation_limit: 20");
        for (filing, provider) in [
            ("Premier Care Dental Management LLC", "PREMIER CARE DENTAL"),
            ("Cornerstone Building Brands, Inc.", "CORNERSTONE BUILDING"),
        ] {
            assert_eq!(compare(filing, provider, &strict), Some(false));
            assert_eq!(compare(filing, provider, &legacy), Some(true));
        }
        for tier in [
            "HOLDINGS",
            "PARENT",
            "MIDCO",
            "BUYER",
            "TOPCO",
            "PURCHASER",
            "FINANCE",
        ] {
            let filing = format!("Premier Care Dental Management {tier} LLC");
            assert_eq!(
                compare(&filing, "PREMIER CARE DENTAL", &legacy),
                Some(false),
                "{tier}"
            );
        }
        for (filing, provider) in [
            ("Extraordinary Technologies LLC", "EXTRAORDINARY"),
            ("Global Dental Team LLC", "GLOBAL DENTAL"),
            (
                "Premier Care DentalCare Management LLC",
                "PREMIER CARE DENTAL",
            ),
            (
                "Premier Care Buyer Management Buyer LLC",
                "PREMIER CARE BUYER",
            ),
        ] {
            assert_eq!(compare(filing, provider, &legacy), Some(false), "{filing}");
        }
    }
}
