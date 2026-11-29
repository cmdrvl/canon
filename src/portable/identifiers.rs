#![forbid(unsafe_code)]

//! `normalize_identifiers`: check and canonicalise identifier keys, and
//! normalise names, in memory.

use super::{PortableError, parse_request};
use crate::{
    keys::KeyNamespace,
    namekit::normalize::{normalize_normality, normalize_openrefine_fingerprint},
};
use serde_json::{Value, json};

pub const NORMALIZE_VERSION: &str = "canon.portable.normalize.v1";

/// The namespace that asks for name normalization instead of a key check.
pub const NAME_NAMESPACE: &str = "name";

/// Normalize a list of identifiers.
///
/// Request: `{"items": [{"namespace": "lei", "value": "..."}, ...]}`.
///
/// A key namespace (`cik`, `lei`, `cusip`, `isin`, `ticker`; any other name is
/// opaque) is checked by [`KeyNamespace::canonicalise`], the rule session
/// ingest applies: a value is accepted in its canonical form or refused with
/// `empty`, `placeholder`, `format` or `check_digit`. A failed check digit is
/// never repaired. The namespace `name` returns the namekit normal form and
/// fingerprint; `"view": "openrefine_fingerprint"` selects that view.
///
/// Items come back in request order, one for one.
pub fn normalize_identifiers(request_json: &str) -> Result<String, PortableError> {
    let request = parse_request(request_json, "The request")?;
    let items = request
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| PortableError::new("invalid_request", "The request needs an items array"))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let field = |name: &str| {
            item.get(name).and_then(Value::as_str).ok_or_else(|| {
                PortableError::new(
                    "invalid_request",
                    format!("items[{index}].{name} must be a string"),
                )
            })
        };
        let (namespace, value) = (field("namespace")?, field("value")?);
        out.push(if namespace.trim().eq_ignore_ascii_case(NAME_NAMESPACE) {
            normalize_name(item, index, value)?
        } else {
            normalize_key(namespace, value)
        });
    }
    Ok(json!({"version": NORMALIZE_VERSION, "items": out}).to_string())
}

fn normalize_key(namespace: &str, value: &str) -> Value {
    let kind = KeyNamespace::from_name(namespace);
    let name = namespace.trim().to_ascii_lowercase();
    match kind.canonicalise(value) {
        Ok(canonical) => json!({
            "namespace": name,
            "value": value,
            "valid": true,
            "canonical": canonical,
            "validated": kind.is_validated(),
        }),
        Err(rejection) => json!({
            "namespace": name,
            "value": value,
            "valid": false,
            "rejection": rejection.reason(),
            "expected": kind.expected_form(),
            "validated": kind.is_validated(),
        }),
    }
}

fn normalize_name(item: &Value, index: usize, value: &str) -> Result<Value, PortableError> {
    let view = item
        .get("view")
        .and_then(Value::as_str)
        .unwrap_or("normality");
    let normal = match view {
        "normality" => normalize_normality(value),
        "openrefine_fingerprint" => normalize_openrefine_fingerprint(value),
        other => {
            return Err(PortableError::new(
                "invalid_request",
                format!("items[{index}].view '{other}' is not normality or openrefine_fingerprint"),
            ));
        }
    };
    Ok(json!({
        "namespace": NAME_NAMESPACE,
        "value": value,
        "valid": !normal.normalized.is_empty(),
        "view": view,
        "canonical": normal.normalized,
        "fingerprint": normal.fingerprint,
        "lossy": normal.lossy,
        "reasons": normal.reason_codes(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(request: Value) -> Value {
        serde_json::from_str(&normalize_identifiers(&request.to_string()).expect("normalizes"))
            .expect("JSON")
    }

    #[test]
    fn keys_are_canonicalised_or_refused_with_the_ingest_reasons() {
        let out = run(json!({"items": [
            {"namespace": "CIK", "value": " 0000320193 "},
            {"namespace": "cusip", "value": "037833100"},
            {"namespace": "cusip", "value": "037833101"},
            {"namespace": "isin", "value": "US0378331005"},
            {"namespace": "lei", "value": "HWUPKR0MPOU8FGXBT394"},
            {"namespace": "lei", "value": "n/a"},
            {"namespace": "ticker", "value": "brk.b"},
            {"namespace": "loan_id", "value": " L-17 "},
            {"namespace": "cik", "value": ""}
        ]}));
        let items = out["items"].as_array().unwrap();
        assert_eq!(out["version"], NORMALIZE_VERSION);
        assert_eq!(items[0]["canonical"], "320193");
        assert_eq!(items[1]["canonical"], "037833100");
        assert_eq!(items[2]["valid"], false);
        assert_eq!(items[2]["rejection"], "check_digit");
        assert!(items[2].get("canonical").is_none(), "never repaired");
        assert_eq!(items[3]["valid"], true);
        assert_eq!(items[4]["valid"], true);
        assert_eq!(items[5]["rejection"], "placeholder");
        assert_eq!(items[6]["canonical"], "BRK.B");
        assert_eq!(items[7]["canonical"], "L-17");
        assert_eq!(items[7]["validated"], false);
        assert_eq!(items[8]["rejection"], "empty");
    }

    #[test]
    fn every_key_answer_is_what_canonicalise_returns() {
        for (namespace, value) in [
            ("cik", "0000000000"),
            ("cik", "12345678901"),
            ("lei", "HWUPKR0MPOU8FGXBT395"),
            ("isin", "US0378331006"),
            ("isin", "us0378331005"),
            ("ticker", "TOO-LONG-TICKER"),
        ] {
            let out = run(json!({"items": [{"namespace": namespace, "value": value}]}));
            let item = &out["items"][0];
            match KeyNamespace::from_name(namespace).canonicalise(value) {
                Ok(canonical) => assert_eq!(item["canonical"], canonical.as_str()),
                Err(rejection) => assert_eq!(item["rejection"], rejection.reason()),
            }
        }
    }

    #[test]
    fn names_return_the_namekit_normal_form() {
        let out = run(json!({"items": [
            {"namespace": "name", "value": "  Apex   Capital,  L.L.C. "},
            {"namespace": "name", "value": "Capital Apex", "view": "openrefine_fingerprint"}
        ]}));
        let expected = normalize_normality("  Apex   Capital,  L.L.C. ");
        assert_eq!(out["items"][0]["canonical"], expected.normalized.as_str());
        assert_eq!(
            out["items"][0]["fingerprint"],
            expected.fingerprint.as_str()
        );
        let fingerprint = normalize_openrefine_fingerprint("Capital Apex");
        assert_eq!(
            out["items"][1]["canonical"],
            fingerprint.normalized.as_str()
        );
    }

    #[test]
    fn a_malformed_request_is_refused_by_code() {
        assert_eq!(normalize_identifiers("{").unwrap_err().code, "invalid_json");
        assert_eq!(
            normalize_identifiers("{}").unwrap_err().code,
            "invalid_request"
        );
        let error = normalize_identifiers(r#"{"items":[{"namespace":"cik"}]}"#).unwrap_err();
        assert_eq!(error.code, "invalid_request");
        assert!(error.message.contains("items[0].value"), "{error}");
        let error = normalize_identifiers(
            r#"{"items":[{"namespace":"name","value":"x","view":"soundex"}]}"#,
        )
        .unwrap_err();
        assert!(error.message.contains("soundex"), "{error}");
    }
}
