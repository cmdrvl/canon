#![forbid(unsafe_code)]

//! Key-observation sidecars: what a document's keys resolved to, without the
//! document.
//!
//! A sidecar says "the document with this digest carried these keys; these
//! resolved to these canonical ids; these did not". The document stays where
//! it is. Under a zero-retention mode (`ordinal` or `hmac`) no key value is
//! written either: the output carries canonical ids, namespaces, counts and
//! tokens only.

use super::{
    PortableError,
    hmac::{hex, hmac_sha256},
    parse_request,
};
use crate::keys::KeyNamespace;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const SIDECAR_VERSION: &str = "canon.key_observation_sidecar.v1";

/// The shortest HMAC key accepted, in bytes.
pub const MIN_HMAC_KEY_BYTES: usize = 16;

enum Redaction {
    Plain,
    Ordinal,
    Hmac { key: Vec<u8>, key_id: String },
}

/// Build the sidecar for one document.
///
/// * `doc_digest`: `<algorithm>:<hex>` of the document bytes (`blake3:...`,
///   `sha256:...`). A file name or path is refused.
/// * `fingerprint_id`: the caller's id for the document shape or template;
///   letters, digits and `._:-`, at most 128 characters.
/// * `keys_json`: `{"registry": {"id", "version"}, "resolved": [{"namespace",
///   "value", "canonical_id", "canonical_type"?}], "unmatched": [{"namespace",
///   "value"}]}`. `registry` is optional.
/// * `redaction_json`: `{"mode": "plain"}`, `{"mode": "ordinal"}` or
///   `{"mode": "hmac", "key_hex": "...", "key_id": "..."}`.
///
/// Keys are compared in canonical form where the namespace has one (a CIK with
/// leading zeros is the same key without them) and trimmed otherwise. Each
/// distinct key is listed once with its `occurrences`.
///
/// * `plain` writes the key as `value`.
/// * `ordinal` writes `ordinal`: 1 for the first distinct key in the request,
///   2 for the next. It links nothing across documents.
/// * `hmac` writes `token`: HMAC-SHA256 under the caller's key of the
///   namespace, a 0x1f byte and the key. The same key under the same HMAC key
///   gives the same token in every document; entries are sorted by token, so
///   request order is not kept. The HMAC key itself is never written.
pub fn emit_observation_sidecar(
    doc_digest: &str,
    fingerprint_id: &str,
    keys_json: &str,
    redaction_json: &str,
) -> Result<String, PortableError> {
    check_digest(doc_digest)?;
    check_fingerprint_id(fingerprint_id)?;
    let redaction = read_redaction(&parse_request(redaction_json, "The redaction mode")?)?;
    let keys = parse_request(keys_json, "The keys")?;

    let mut ordinals = BTreeMap::<(String, String), usize>::new();
    let mut resolved = Section::default();
    for (index, item) in list(&keys, "resolved")?.iter().enumerate() {
        let (namespace, value, valid) = read_key(item, "resolved", index)?;
        let canonical_id = text(item, "canonical_id")
            .ok_or_else(|| invalid(format!("resolved[{index}].canonical_id must be a string")))?;
        let mut extra = Map::new();
        extra.insert("canonical_id".to_string(), json!(canonical_id));
        if let Some(canonical_type) = text(item, "canonical_type") {
            extra.insert("canonical_type".to_string(), json!(canonical_type));
        }
        resolved.add(namespace, value, valid, extra, &mut ordinals);
    }
    let mut unmatched = Section::default();
    for (index, item) in list(&keys, "unmatched")?.iter().enumerate() {
        let (namespace, value, valid) = read_key(item, "unmatched", index)?;
        unmatched.add(namespace, value, valid, Map::new(), &mut ordinals);
    }

    let (resolved, unmatched) = (resolved.finish(&redaction), unmatched.finish(&redaction));
    let mut out = Map::new();
    out.insert("version".to_string(), json!(SIDECAR_VERSION));
    out.insert("doc_digest".to_string(), json!(doc_digest));
    out.insert("fingerprint_id".to_string(), json!(fingerprint_id));
    if let Some(registry) = keys.get("registry").filter(|value| value.is_object()) {
        out.insert("registry".to_string(), registry.clone());
    }
    out.insert(
        "redaction".to_string(),
        match &redaction {
            Redaction::Plain => json!({"mode": "plain", "zero_retention": false}),
            Redaction::Ordinal => json!({"mode": "ordinal", "zero_retention": true}),
            Redaction::Hmac { key_id, .. } => json!({
                "mode": "hmac",
                "zero_retention": true,
                "algorithm": "HMAC-SHA256",
                "key_id": key_id,
            }),
        },
    );
    out.insert(
        "summary".to_string(),
        json!({"resolved": resolved.len(), "unmatched": unmatched.len()}),
    );
    out.insert("resolved".to_string(), Value::Array(resolved));
    out.insert("unmatched".to_string(), Value::Array(unmatched));
    Ok(Value::Object(out).to_string())
}

struct Observed {
    namespace: String,
    key: String,
    valid: bool,
    ordinal: usize,
    occurrences: usize,
    extra: Map<String, Value>,
}

/// The distinct keys of one list, in first-seen order.
#[derive(Default)]
struct Section {
    order: Vec<(String, String, String)>,
    items: BTreeMap<(String, String, String), Observed>,
}

impl Section {
    fn add(
        &mut self,
        namespace: String,
        key: String,
        valid: bool,
        extra: Map<String, Value>,
        ordinals: &mut BTreeMap<(String, String), usize>,
    ) {
        let next = ordinals.len() + 1;
        let ordinal = *ordinals
            .entry((namespace.clone(), key.clone()))
            .or_insert(next);
        // A key resolved to two ids is two observations.
        let id = extra
            .get("canonical_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let slot = (namespace.clone(), key.clone(), id);
        if let Some(seen) = self.items.get_mut(&slot) {
            seen.occurrences += 1;
            return;
        }
        self.order.push(slot.clone());
        self.items.insert(
            slot,
            Observed {
                namespace,
                key,
                valid,
                ordinal,
                occurrences: 1,
                extra,
            },
        );
    }

    fn finish(self, redaction: &Redaction) -> Vec<Value> {
        let mut rows = Vec::with_capacity(self.order.len());
        for slot in &self.order {
            let Some(seen) = self.items.get(slot) else {
                continue;
            };
            let mut row = Map::new();
            row.insert("namespace".to_string(), json!(seen.namespace));
            let sort_key = match redaction {
                Redaction::Plain => {
                    row.insert("value".to_string(), json!(seen.key));
                    String::new()
                }
                Redaction::Ordinal => {
                    row.insert("ordinal".to_string(), json!(seen.ordinal));
                    String::new()
                }
                Redaction::Hmac { key, .. } => {
                    let token = key_token(key, &seen.namespace, &seen.key);
                    row.insert("token".to_string(), json!(token));
                    token
                }
            };
            row.insert("valid".to_string(), json!(seen.valid));
            row.insert("occurrences".to_string(), json!(seen.occurrences));
            row.extend(seen.extra.clone());
            rows.push((sort_key, Value::Object(row)));
        }
        if matches!(redaction, Redaction::Hmac { .. }) {
            rows.sort_by(|left, right| {
                (&left.0, left.1["canonical_id"].as_str())
                    .cmp(&(&right.0, right.1["canonical_id"].as_str()))
            });
        }
        rows.into_iter().map(|(_, row)| row).collect()
    }
}

/// The token of one key: lower-case hex of HMAC-SHA256 over the namespace, a
/// 0x1f byte, and the key.
pub fn key_token(hmac_key: &[u8], namespace: &str, key: &str) -> String {
    let mut message = Vec::with_capacity(namespace.len() + 1 + key.len());
    message.extend_from_slice(namespace.as_bytes());
    message.push(0x1f);
    message.extend_from_slice(key.as_bytes());
    hex(&hmac_sha256(hmac_key, &message))
}

fn invalid(message: String) -> PortableError {
    PortableError::new("invalid_request", message)
}

fn text<'a>(item: &'a Value, field: &str) -> Option<&'a str> {
    item.get(field).and_then(Value::as_str)
}

fn list<'a>(keys: &'a Value, field: &str) -> Result<&'a [Value], PortableError> {
    match keys.get(field) {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(invalid(format!("{field} must be an array"))),
    }
}

/// The lower-case namespace, the key in comparable form, and whether the
/// namespace's check accepted it.
fn read_key(
    item: &Value,
    section: &str,
    index: usize,
) -> Result<(String, String, bool), PortableError> {
    let field = |name: &str| {
        text(item, name)
            .ok_or_else(|| invalid(format!("{section}[{index}].{name} must be a string")))
    };
    let (namespace, value) = (field("namespace")?, field("value")?);
    let name = namespace.trim().to_ascii_lowercase();
    if name.is_empty() || value.trim().is_empty() {
        return Err(invalid(format!(
            "{section}[{index}] needs a non-empty namespace and value"
        )));
    }
    Ok(match KeyNamespace::from_name(&name).canonicalise(value) {
        Ok(canonical) => (name, canonical, true),
        Err(_) => (name, value.trim().to_string(), false),
    })
}

fn check_digest(doc_digest: &str) -> Result<(), PortableError> {
    let ok = doc_digest
        .split_once(':')
        .is_some_and(|(algorithm, digest)| {
            !algorithm.is_empty()
                && algorithm
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && digest.len() >= 32
                && digest.len() <= 128
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
    if ok {
        Ok(())
    } else {
        Err(PortableError::new(
            "invalid_doc_digest",
            "doc_digest must be <algorithm>:<lower-case hex>, for example blake3:<64 hex>",
        ))
    }
}

fn check_fingerprint_id(fingerprint_id: &str) -> Result<(), PortableError> {
    let ok = !fingerprint_id.is_empty()
        && fingerprint_id.len() <= 128
        && fingerprint_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(PortableError::new(
            "invalid_fingerprint_id",
            "fingerprint_id must be 1 to 128 of letters, digits and . _ : -",
        ))
    }
}

fn read_redaction(value: &Value) -> Result<Redaction, PortableError> {
    let bad = |message: &str| PortableError::new("invalid_redaction", message);
    match text(value, "mode") {
        Some("plain") => Ok(Redaction::Plain),
        Some("ordinal") => Ok(Redaction::Ordinal),
        Some("hmac") => {
            let key_hex = text(value, "key_hex").ok_or_else(|| bad("hmac needs key_hex"))?;
            let key_id = text(value, "key_id")
                .filter(|id| check_fingerprint_id(id).is_ok())
                .ok_or_else(|| bad("hmac needs a key_id of letters, digits and . _ : -"))?;
            let key = decode_hex(key_hex).ok_or_else(|| bad("key_hex is not hex"))?;
            if key.len() < MIN_HMAC_KEY_BYTES {
                return Err(bad("key_hex must be at least 16 bytes (32 hex characters)"));
            }
            Ok(Redaction::Hmac {
                key,
                key_id: key_id.to_string(),
            })
        }
        _ => Err(bad("mode must be plain, ordinal or hmac")),
    }
}

fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "blake3:af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";
    const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn keys() -> String {
        json!({
            "registry": {"id": "issuers", "version": "2.1.0"},
            "resolved": [
                {"namespace": "CIK", "value": "0000320193", "canonical_id": "ISS-001", "canonical_type": "issuer"},
                {"namespace": "cik", "value": "320193", "canonical_id": "ISS-001", "canonical_type": "issuer"}
            ],
            "unmatched": [
                {"namespace": "cusip", "value": "037833100"},
                {"namespace": "loan_id", "value": "L-17-SECRET"},
                {"namespace": "cusip", "value": "037833101"}
            ]
        })
        .to_string()
    }

    fn emit(redaction: Value) -> Value {
        serde_json::from_str(
            &emit_observation_sidecar(DIGEST, "tape.v3", &keys(), &redaction.to_string())
                .expect("sidecar"),
        )
        .expect("JSON")
    }

    #[test]
    fn plain_mode_lists_each_distinct_key_once_in_canonical_form() {
        let out = emit(json!({"mode": "plain"}));
        assert_eq!(out["version"], SIDECAR_VERSION);
        assert_eq!(out["redaction"]["zero_retention"], false);
        assert_eq!(out["summary"], json!({"resolved": 1, "unmatched": 3}));
        assert_eq!(out["resolved"][0]["value"], "320193");
        assert_eq!(out["resolved"][0]["occurrences"], 2);
        assert_eq!(out["resolved"][0]["canonical_id"], "ISS-001");
        assert_eq!(out["unmatched"][2]["valid"], false, "bad check digit");
    }

    #[test]
    fn zero_retention_modes_write_no_key_value() {
        for redaction in [
            json!({"mode": "ordinal"}),
            json!({"mode": "hmac", "key_hex": KEY_HEX, "key_id": "k-2026"}),
        ] {
            let text = emit_observation_sidecar(DIGEST, "tape.v3", &keys(), &redaction.to_string())
                .expect("sidecar");
            for secret in ["320193", "037833100", "037833101", "L-17-SECRET", KEY_HEX] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
            let out: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(out["redaction"]["zero_retention"], true);
            assert_eq!(out["resolved"][0]["canonical_id"], "ISS-001");
            assert_eq!(out["summary"], json!({"resolved": 1, "unmatched": 3}));
        }
    }

    #[test]
    fn ordinals_number_distinct_keys_in_request_order() {
        let out = emit(json!({"mode": "ordinal"}));
        assert_eq!(out["resolved"][0]["ordinal"], 1);
        let ordinals = out["unmatched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["ordinal"].as_u64().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ordinals, [2, 3, 4]);
    }

    #[test]
    fn hmac_tokens_are_the_documented_construction_and_stable_across_documents() {
        let out = emit(json!({"mode": "hmac", "key_hex": KEY_HEX, "key_id": "k-2026"}));
        let key = decode_hex(KEY_HEX).unwrap();
        assert_eq!(out["redaction"]["algorithm"], "HMAC-SHA256");
        assert_eq!(out["redaction"]["key_id"], "k-2026");
        assert_eq!(
            out["resolved"][0]["token"],
            hex(&hmac_sha256(&key, b"cik\x1f320193")).as_str()
        );
        let tokens = out["unmatched"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["token"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        let mut sorted = tokens.clone();
        sorted.sort();
        assert_eq!(tokens, sorted, "sorted by token, not request order");
        assert!(tokens.contains(&key_token(&key, "loan_id", "L-17-SECRET")));

        // Another document, another key order: the same key, the same token.
        let other = emit_observation_sidecar(
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "tape.v3",
            &json!({"unmatched": [{"namespace": "LOAN_ID", "value": " L-17-SECRET "}]}).to_string(),
            &json!({"mode": "hmac", "key_hex": KEY_HEX, "key_id": "k-2026"}).to_string(),
        )
        .unwrap();
        assert!(other.contains(&key_token(&key, "loan_id", "L-17-SECRET")));
        // A different HMAC key gives a different token.
        assert_ne!(
            key_token(&key, "loan_id", "L-17-SECRET"),
            key_token(&[7; 32], "loan_id", "L-17-SECRET")
        );
    }

    #[test]
    fn bad_arguments_are_refused_by_code() {
        let plain = json!({"mode": "plain"}).to_string();
        let refuse = |digest: &str, id: &str, keys: &str, redaction: &str| {
            emit_observation_sidecar(digest, id, keys, redaction)
                .unwrap_err()
                .code
        };
        assert_eq!(
            refuse("loan_tape_2026.xlsx", "t", "{}", &plain),
            "invalid_doc_digest"
        );
        assert_eq!(
            refuse("blake3:ABCD", "t", "{}", &plain),
            "invalid_doc_digest"
        );
        assert_eq!(
            refuse(DIGEST, "a name with spaces", "{}", &plain),
            "invalid_fingerprint_id"
        );
        assert_eq!(
            refuse(DIGEST, "t", "{}", r#"{"mode":"none"}"#),
            "invalid_redaction"
        );
        assert_eq!(
            refuse(
                DIGEST,
                "t",
                "{}",
                r#"{"mode":"hmac","key_hex":"0011","key_id":"k"}"#
            ),
            "invalid_redaction"
        );
        assert_eq!(
            refuse(
                DIGEST,
                "t",
                r#"{"resolved":[{"namespace":"cik","value":"1"}]}"#,
                &plain
            ),
            "invalid_request"
        );
        assert_eq!(
            refuse(
                DIGEST,
                "t",
                r#"{"unmatched":[{"namespace":"cik","value":" "}]}"#,
                &plain
            ),
            "invalid_request"
        );
    }
}
