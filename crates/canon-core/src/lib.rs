#![forbid(unsafe_code)]

//! canon-core: canon's in-memory API, built for `wasm32-unknown-unknown`.
//!
//! * [`normalize_identifiers`]: check and canonicalise CIK, LEI, CUSIP, ISIN
//!   and ticker keys, and normalise names.
//! * [`lookup_snapshot_json`]: exact lookup against a registry snapshot
//!   written by `canon registry export --format lookup-snapshot`.
//! * [`emit_observation_sidecar`]: what a document's keys resolved to, without
//!   the document or, under a zero-retention mode, the keys.
//!
//! Each takes JSON text and returns JSON text. None reads a file, a database,
//! the network or a clock.
//!
//! The modules below are the canon crate's own files, included by path. They
//! may refer to each other through `crate::` and to nothing else in canon.

#[path = "../../../src/identity_scope.rs"]
pub mod identity_scope;
#[path = "../../../src/keys/mod.rs"]
pub mod keys;
#[path = "../../../src/namekit/mod.rs"]
pub mod namekit;
#[path = "../../../src/portable/mod.rs"]
pub mod portable;

pub use portable::{
    PortableError, emit_observation_sidecar, lookup_snapshot_json, normalize_identifiers,
};
