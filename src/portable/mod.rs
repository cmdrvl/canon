#![forbid(unsafe_code)]

//! The in-memory library API: identifier normalization, lookup against an
//! exported registry snapshot, and key-observation sidecars.
//!
//! Everything here takes strings and returns strings. Nothing reads a file,
//! opens a database, calls the network or reads a clock, so the module
//! compiles to `wasm32-unknown-unknown`. The `canon-core` crate builds this
//! module, [`crate::keys`], [`crate::namekit`] and [`crate::identity_scope`]
//! from these same source files, so code here may use only those modules and
//! `serde`, `serde_json`, `sha2` and `rapidfuzz`.

pub mod hmac;
pub mod identifiers;
pub mod sidecar;
pub mod snapshot;

pub use identifiers::normalize_identifiers;
pub use sidecar::emit_observation_sidecar;
pub use snapshot::lookup_snapshot_json;

use serde::Serialize;

/// Why a call was refused. `code` is stable; `message` is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortableError {
    pub code: &'static str,
    pub message: String,
}

impl PortableError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The refusal as the JSON a caller across a wasm boundary receives.
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "outcome": "refusal",
            "refusal": {"code": self.code, "message": self.message},
        })
        .to_string()
    }
}

impl std::fmt::Display for PortableError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for PortableError {}

pub(crate) fn parse_request(text: &str, what: &str) -> Result<serde_json::Value, PortableError> {
    serde_json::from_str(text)
        .map_err(|error| PortableError::new("invalid_json", format!("{what} is not JSON: {error}")))
}
