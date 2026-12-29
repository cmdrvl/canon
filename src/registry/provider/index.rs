//! Offline, versioned candidate postings. Only a verified package can
//! advance a head. A reader pins the SQLite snapshot before its first lookup.
use super::frozen::{self, Outcome};
use crate::{
    keys::KeyNamespace,
    provider_sdk::{
        ProviderFactRecord, ProviderSdkError, ProviderSdkErrorCode as Code, ProviderSdkResult,
        canonical_digest,
    },
};
use chrono::NaiveDate;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::Duration,
};

const APPLICATION_ID: i64 = 0x434e4958;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS releases (
    generation INTEGER PRIMARY KEY,
    snapshot TEXT UNIQUE NOT NULL,
    revision TEXT UNIQUE NOT NULL,
    lineage TEXT NOT NULL,
    manifest TEXT UNIQUE NOT NULL,
    metadata TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS records (
    id TEXT NOT NULL, start INTEGER NOT NULL, stop INTEGER,
    key_value TEXT, candidate TEXT, fact TEXT NOT NULL, digest TEXT NOT NULL,
    PRIMARY KEY(id,start)
);
CREATE UNIQUE INDEX IF NOT EXISTS current_record ON records(id) WHERE stop IS NULL;
CREATE INDEX IF NOT EXISTS by_key ON records(key_value,id) WHERE stop IS NULL;
CREATE INDEX IF NOT EXISTS by_candidate ON records(candidate,id) WHERE stop IS NULL;
CREATE INDEX IF NOT EXISTS by_start ON records(start);
CREATE INDEX IF NOT EXISTS by_stop ON records(stop) WHERE stop IS NOT NULL;
CREATE TABLE IF NOT EXISTS parts (
    generation INTEGER NOT NULL, path TEXT NOT NULL, digest TEXT NOT NULL,
    PRIMARY KEY(generation,path)
);
CREATE TABLE IF NOT EXISTS joins (
    kind TEXT NOT NULL, selector TEXT NOT NULL, cap INTEGER NOT NULL,
    facts TEXT NOT NULL, digest TEXT NOT NULL,
    PRIMARY KEY(kind,selector,cap)
);";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub snapshot: String,
    pub revision: String,
    pub source: String,
    pub scope: String,
    pub as_of: String,
    #[serde(default)]
    pub profile_digest: String,
    pub namespace: String,
    pub candidate_field: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub origin_ids: Vec<String>,
    pub sequence: u64,
    pub changed_records: usize,
    pub tombstones: usize,
    pub changed_parts: usize,
    pub peak_buffered_records: usize,
    pub cache_hit: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Selector<'a> {
    Key(&'a str),
    Candidate(&'a str),
}

#[derive(Debug, Serialize)]
pub struct Matches {
    pub snapshot: String,
    pub complete: bool,
    pub postings_visited: usize,
    pub cache_hit: bool,
    pub facts: Vec<ProviderFactRecord>,
}

/// Both sides of a move matter. A previous posting can invalidate an
/// existing join even when its replacement has a different selector.
#[derive(Debug, Default, Serialize)]
pub struct ChangedSelectors {
    pub keys: BTreeSet<String>,
    pub candidates: BTreeSet<String>,
}

fn invalid(message: &str) -> ProviderSdkError {
    ProviderSdkError::new(Code::ArtifactContract, message)
}

fn db(error: rusqlite::Error) -> ProviderSdkError {
    ProviderSdkError::new(Code::CheckpointConflict, format!("provider index: {error}"))
}

fn check_database(conn: &Connection, creating: bool) -> ProviderSdkResult<()> {
    let application: i64 = conn
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .map_err(db)?;
    if application == APPLICATION_ID {
        return Ok(());
    }
    if creating && application == 0 {
        let empty: bool = conn
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
                [],
                |row| row.get(0),
            )
            .map_err(db)?;
        if empty {
            return Ok(());
        }
    }
    Err(invalid("database belongs to a different application"))
}

struct Head {
    generation: i64,
    lineage: String,
    manifest: String,
    snapshot: Snapshot,
}

fn head(conn: &Connection) -> ProviderSdkResult<Option<Head>> {
    let row = conn.query_row(
        "SELECT generation,lineage,manifest,metadata FROM releases ORDER BY generation DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get::<_, String>(3)?)),
    ).optional().map_err(db)?;
    row.map(|(generation, lineage, manifest, metadata)| {
        let snapshot =
            serde_json::from_str(&metadata).map_err(|_| invalid("invalid index metadata"))?;
        Ok(Head {
            generation,
            lineage,
            manifest,
            snapshot,
        })
    })
    .transpose()
}

fn date(s: &str) -> ProviderSdkResult<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| invalid("invalid effective date"))
}

fn postings(
    fact: &ProviderFactRecord,
    namespace: &str,
    candidate: &str,
    delta: bool,
) -> ProviderSdkResult<(Option<String>, Option<String>)> {
    let fields = &fact.fields;
    let operation = fields.get("operation").map(String::as_str);
    if delta && operation == Some("delete") {
        return Ok((None, None));
    }
    if operation != Some("upsert") && (delta || operation.is_some()) {
        return Err(invalid("expected an explicit upsert or tombstone"));
    }
    if fields.get("identifier_namespace").map(String::as_str) != Some(namespace) {
        return Err(invalid("wrong identifier namespace"));
    }
    let key = fields
        .get("value")
        .ok_or_else(|| invalid("missing identifier"))?;
    let key = KeyNamespace::from_name(namespace)
        .canonicalise(key)
        .map_err(|_| invalid("invalid identifier"))?;
    let candidate = fields
        .get(candidate)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| invalid("missing candidate field"))?;
    Ok((Some(key), Some(candidate.clone())))
}

/// Install a verified full release or the next declared delta. SQLite's
/// immediate transaction serializes writers, including the predecessor check.
pub fn refresh(database: &Path, manifest: &Path, profile: &Path) -> ProviderSdkResult<Snapshot> {
    let raw = frozen::bounded_bytes(manifest)?;
    let input: serde_json::Value =
        serde_json::from_slice(&raw).map_err(|_| invalid("invalid input manifest"))?;
    if input["version"] == super::sec_edgar::SNAPSHOT_VERSION {
        let release = super::sec_edgar::local_release(manifest, &raw, profile)?;
        return install(database, release);
    }
    if input["profile_version"] == super::sec_edgar::PROFILE_VERSION {
        return install(
            database,
            super::sec_edgar::portable_release(manifest, profile)?,
        );
    }
    if input["version"] == super::gleif::SNAPSHOT_VERSION {
        return install(
            database,
            super::gleif::local_release(manifest, &raw, profile)?,
        );
    }
    if input["profile_version"] == super::gleif::PROFILE_VERSION {
        return install(database, super::gleif::portable_release(manifest, profile)?);
    }
    let Outcome::Complete(package) = frozen::read_indexed(manifest, profile)? else {
        return Err(invalid("interrupted provider input"));
    };
    let input = &package.input;
    let source = &input.source_manifest;
    let mapping = package
        .projection
        .as_ref()
        .ok_or_else(|| invalid("missing projection"))?;
    if !input.complete
        || !package.package.quarantined_rows.is_empty()
        || mapping.namespace.is_empty()
        || mapping.match_field.trim().is_empty()
        || mapping.match_field == "as_of"
    {
        return Err(invalid("index requires a complete projection"));
    }
    let lineage = canonical_digest(&json!({
        "version":1,"source":source.source_id,"source_version":source.source_version,
        "provider":input.provider_manifest.provider_id,"parser":input.provider_manifest.parser,
        "mapping":input.provider_manifest.mapping,"grain":input.grain,"scope":input.scope,
        "origins":input.origin_ids,"bindings":input.package_bindings,
        "namespace":mapping.namespace,"candidate":mapping.match_field
    }))?;
    let result = Snapshot {
        revision: source.source_revision.clone(),
        source: source.source_id.clone(),
        scope: input.scope.clone(),
        as_of: input.as_of.clone(),
        profile_digest: input.profile_blake3.clone(),
        namespace: mapping.namespace.clone(),
        candidate_field: mapping.match_field.clone(),
        origin_ids: input.origin_ids.clone(),
        sequence: input.delta.as_ref().map_or(0, |d| d.sequence),
        peak_buffered_records: package.peak_buffered_records,
        ..Snapshot::default()
    };
    install(
        database,
        Release {
            result,
            lineage,
            manifest_digest: package.manifest_digest,
            content_digest: package.package.content_digest,
            delta: package.input.delta,
            parts: package.input.parts,
            facts: package.package.facts,
        },
    )
}

pub(super) struct Release {
    pub result: Snapshot,
    pub lineage: String,
    pub manifest_digest: String,
    pub content_digest: String,
    pub delta: Option<frozen::Delta>,
    pub parts: Vec<frozen::Part>,
    pub facts: Vec<ProviderFactRecord>,
}

fn install(database: &Path, release: Release) -> ProviderSdkResult<Snapshot> {
    let Release {
        mut result,
        lineage,
        manifest_digest,
        content_digest,
        delta,
        parts: supplied,
        facts,
    } = release;
    if std::fs::symlink_metadata(database).is_ok_and(|m| !m.is_file()) {
        return Err(invalid("index must be a regular file"));
    }
    let mut conn = Connection::open(database).map_err(db)?;
    conn.busy_timeout(Duration::from_secs(15)).map_err(db)?;
    check_database(&conn, true)?;
    conn.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
    )
    .map_err(db)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(db)?;
    check_database(&tx, true)?;
    tx.execute_batch(SCHEMA).map_err(db)?;
    tx.pragma_update(None, "application_id", APPLICATION_ID)
        .map_err(db)?;
    let previous = head(&tx)?;
    if let Some(old) = &previous {
        if old.lineage != lineage {
            return Err(invalid("source, parser, selector or scope changed"));
        }
        if old.manifest == manifest_digest {
            // A verified replay can also install a missing cache table.
            tx.commit().map_err(db)?;
            return Ok(Snapshot {
                cache_hit: true,
                changed_parts: 0,
                changed_records: 0,
                tombstones: 0,
                ..old.snapshot.clone()
            });
        }
        if date(&result.as_of)? < date(&old.snapshot.as_of)? {
            return Err(invalid("stale release"));
        }
    }
    let delta = delta.as_ref();
    if let Some(delta) = delta {
        let old = previous
            .as_ref()
            .map(|old| &old.snapshot)
            .ok_or_else(|| invalid("missing delta base"))?;
        if delta.previous != old.snapshot || old.sequence.checked_add(1) != Some(delta.sequence) {
            return Err(ProviderSdkError::new(
                Code::CheckpointConflict,
                "missing or reordered delta",
            ));
        }
    }
    let generation = previous.as_ref().map_or(1, |old| old.generation + 1);
    result.snapshot = canonical_digest(&json!({
        "version":1,"lineage":lineage,"manifest":manifest_digest,
        "package":content_digest,
        "previous":previous.as_ref().map(|old| &old.snapshot.snapshot)
    }))?;
    let mut parts = BTreeMap::new();
    if let Some(old) = &previous {
        let mut stmt = tx
            .prepare("SELECT path,digest FROM parts WHERE generation=?")
            .map_err(db)?;
        parts = stmt
            .query_map([old.generation], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?;
    }
    for part in &supplied {
        if parts.remove(&part.path).as_ref() != Some(&part.content_digest) {
            result.changed_parts += 1;
        }
        tx.execute(
            "INSERT INTO parts VALUES(?,?,?)",
            params![generation, part.path, part.content_digest],
        )
        .map_err(db)?;
    }
    if delta.is_none() {
        result.changed_parts += parts.len();
    } else {
        for (path, digest) in parts {
            tx.execute(
                "INSERT INTO parts VALUES(?,?,?)",
                params![generation, path, digest],
            )
            .map_err(db)?;
        }
    }
    apply(&tx, &facts, delta.is_some(), generation, &mut result)?;
    if previous
        .as_ref()
        .is_some_and(|old| old.snapshot.profile_digest != result.profile_digest)
    {
        tx.execute("DELETE FROM joins", []).map_err(db)?;
    } else {
        let affected = changed_selectors(&tx, generation)?;
        let mut invalidate = tx
            .prepare("DELETE FROM joins WHERE kind=? AND selector=?")
            .map_err(db)?;
        for key in affected.keys {
            invalidate.execute(params!["key", key]).map_err(db)?;
        }
        for candidate in affected.candidates {
            invalidate
                .execute(params!["candidate", candidate])
                .map_err(db)?;
        }
    }
    let metadata =
        serde_json::to_string(&result).map_err(|_| invalid("unrepresentable snapshot"))?;
    tx.execute(
        "INSERT INTO releases VALUES(?,?,?,?,?,?)",
        params![
            generation,
            result.snapshot,
            result.revision,
            lineage,
            manifest_digest,
            metadata
        ],
    )
    .map_err(db)?;
    #[cfg(debug_assertions)]
    if std::env::var_os("CANON_TEST_INTERRUPT_PROVIDER_INDEX").as_deref()
        == Some(std::ffi::OsStr::new("before_commit"))
    {
        std::process::exit(86);
    }
    tx.commit().map_err(db)?;
    Ok(result)
}

fn apply(
    tx: &Connection,
    facts: &[ProviderFactRecord],
    delta: bool,
    generation: i64,
    result: &mut Snapshot,
) -> ProviderSdkResult<()> {
    let mut existing = tx
        .prepare("SELECT digest,key_value FROM records WHERE id=? AND stop IS NULL")
        .map_err(db)?;
    let mut retire = tx
        .prepare("UPDATE records SET stop=? WHERE id=? AND stop IS NULL")
        .map_err(db)?;
    let mut insert = tx
        .prepare("INSERT INTO records VALUES(?,?,NULL,?,?,?,?)")
        .map_err(db)?;
    if !delta {
        tx.execute("CREATE TEMP TABLE supplied(id TEXT PRIMARY KEY)", [])
            .map_err(db)?;
    }
    for fact in facts {
        let id = &fact.fact_key;
        let (key, candidate) = postings(fact, &result.namespace, &result.candidate_field, delta)?;
        let start = fact
            .fields
            .get("effective_from")
            .map(|s| date(s))
            .transpose()?;
        let end = fact
            .fields
            .get("effective_to")
            .map(|s| date(s))
            .transpose()?;
        if start.zip(end).is_some_and(|(a, b)| a > b) {
            return Err(invalid("reversed effective interval"));
        }
        if !delta {
            tx.execute("INSERT INTO supplied VALUES(?)", [id])
                .map_err(db)?;
        }
        let digest = canonical_digest(fact)?;
        let prior = existing
            .query_row([id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .optional()
            .map_err(db)?;
        if key.is_none() {
            if prior.as_ref().is_none_or(|(_, k)| k.is_none()) {
                return Err(invalid("tombstone has no active predecessor"));
            }
            result.tombstones += 1;
        }
        if prior.as_ref().is_some_and(|(d, _)| d == &digest) {
            continue;
        }
        if prior.is_some() {
            retire.execute(params![generation, id]).map_err(db)?;
        }
        let bytes = serde_json::to_string(fact).map_err(|_| invalid("unrepresentable record"))?;
        insert
            .execute(params![id, generation, key, candidate, bytes, digest])
            .map_err(db)?;
        result.changed_records += 1;
    }
    if !delta {
        let removed = tx.execute("UPDATE records SET stop=? WHERE stop IS NULL AND id NOT IN (SELECT id FROM supplied)",[generation]).map_err(db)?;
        result.changed_records += removed;
    }
    Ok(())
}

pub struct Reader {
    conn: Connection,
    generation: i64,
    pub snapshot: Snapshot,
}

/// Join a declared selector against a pinned release. Only complete results
/// are reusable. Refresh invalidates both sides of a move before publishing.
pub fn join(
    database: &Path,
    expected: &str,
    selector: Selector<'_>,
    cap: usize,
) -> ProviderSdkResult<Matches> {
    let reader = Reader::pin(database, expected, true)?;
    let (kind, value) = reader.normalize(selector, cap)?;
    let cached = reader
        .conn
        .query_row(
            "SELECT facts,digest FROM joins WHERE kind=? AND selector=? AND cap=?",
            params![kind, value, cap],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(db)?;
    let result = if let Some((data, digest)) = cached {
        let facts: Vec<ProviderFactRecord> =
            serde_json::from_str(&data).map_err(|_| invalid("invalid cached join"))?;
        if facts.len() > cap
            || canonical_digest(&(kind, &value, cap, &reader.snapshot.profile_digest, &facts))?
                != digest
        {
            return Err(ProviderSdkError::new(
                Code::DigestMismatch,
                "corrupt cached join",
            ));
        }
        Matches {
            snapshot: reader.snapshot.snapshot.clone(),
            complete: true,
            postings_visited: 0,
            cache_hit: true,
            facts,
        }
    } else {
        let matches = reader.lookup(selector, cap)?;
        if matches.complete {
            let data = serde_json::to_string(&matches.facts)
                .map_err(|_| invalid("unrepresentable join"))?;
            let digest = canonical_digest(&(
                kind,
                &value,
                cap,
                &reader.snapshot.profile_digest,
                &matches.facts,
            ))?;
            reader
                .conn
                .execute(
                    "INSERT INTO joins VALUES(?,?,?,?,?)",
                    params![kind, value, cap, data, digest],
                )
                .map_err(db)?;
        }
        matches
    };
    reader.conn.execute_batch("COMMIT").map_err(db)?;
    Ok(result)
}

impl Reader {
    pub fn open(database: &Path, expected: &str) -> ProviderSdkResult<Self> {
        Self::pin(database, expected, false)
    }

    fn pin(database: &Path, expected: &str, cache: bool) -> ProviderSdkResult<Self> {
        let flags = if cache {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(database, flags).map_err(db)?;
        conn.busy_timeout(Duration::from_secs(15)).map_err(db)?;
        conn.execute_batch(if cache {
            "PRAGMA trusted_schema=OFF; BEGIN IMMEDIATE"
        } else {
            "PRAGMA trusted_schema=OFF; BEGIN"
        })
        .map_err(db)?;
        check_database(&conn, false)?;
        if cache && !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='joins')",
            [],|row|row.get::<_,bool>(0)
        ).map_err(db)? {
            return Err(invalid("refresh the verified input manifest before querying this index"));
        }
        let Head {
            generation,
            snapshot,
            ..
        } = head(&conn)?.ok_or_else(|| invalid("empty provider index"))?;
        if snapshot.snapshot != expected {
            return Err(ProviderSdkError::new(
                Code::CheckpointConflict,
                "snapshot pin changed",
            ));
        }
        Ok(Self {
            conn,
            generation,
            snapshot,
        })
    }

    /// Selectors affected by the transition into this pinned generation.
    /// Unchanged rows do not participate in this query.
    pub fn changed_selectors(&self) -> ProviderSdkResult<ChangedSelectors> {
        changed_selectors(&self.conn, self.generation)
    }

    fn normalize(
        &self,
        selector: Selector<'_>,
        max_fanout: usize,
    ) -> ProviderSdkResult<(&'static str, String)> {
        if !(1..=100_000).contains(&max_fanout) {
            return Err(invalid("fanout must be between 1 and 100000"));
        }
        Ok(match selector {
            Selector::Key(key) => (
                "key",
                KeyNamespace::from_name(&self.snapshot.namespace)
                    .canonicalise(key)
                    .map_err(|_| invalid("invalid identifier"))?,
            ),
            Selector::Candidate(value) => ("candidate", value.to_owned()),
        })
    }

    pub fn lookup(&self, selector: Selector<'_>, max_fanout: usize) -> ProviderSdkResult<Matches> {
        let (_, value) = self.normalize(selector, max_fanout)?;
        let sql = match selector {
            Selector::Key(_) => {
                "SELECT fact,digest FROM records WHERE key_value=? AND stop IS NULL ORDER BY id LIMIT ?"
            }
            Selector::Candidate(_) => {
                "SELECT fact,digest FROM records WHERE candidate=? AND stop IS NULL ORDER BY id LIMIT ?"
            }
        };
        let mut stmt = self.conn.prepare_cached(sql).map_err(db)?;
        let mut rows = stmt.query(params![value, max_fanout + 1]).map_err(db)?;
        let mut facts = Vec::new();
        while let Some(row) = rows.next().map_err(db)? {
            let data: String = row.get(0).map_err(db)?;
            let digest: String = row.get(1).map_err(db)?;
            let fact: ProviderFactRecord =
                serde_json::from_str(&data).map_err(|_| invalid("invalid indexed fact"))?;
            let (key, candidate) = postings(
                &fact,
                &self.snapshot.namespace,
                &self.snapshot.candidate_field,
                false,
            )?;
            let actual = match selector {
                Selector::Key(_) => key,
                Selector::Candidate(_) => candidate,
            };
            if actual.as_ref() != Some(&value) || canonical_digest(&fact)? != digest {
                return Err(ProviderSdkError::new(
                    Code::DigestMismatch,
                    "corrupt provider posting",
                ));
            }
            facts.push(fact);
        }
        let postings_visited = facts.len();
        let complete = postings_visited <= max_fanout;
        if !complete {
            facts.clear();
        }
        Ok(Matches {
            snapshot: self.snapshot.snapshot.clone(),
            complete,
            postings_visited,
            cache_hit: false,
            facts,
        })
    }
}

fn changed_selectors(conn: &Connection, generation: i64) -> ProviderSdkResult<ChangedSelectors> {
    let mut stmt = conn
        .prepare(
            "SELECT key_value,candidate FROM records WHERE start=?1
             UNION ALL SELECT key_value,candidate FROM records WHERE stop=?1",
        )
        .map_err(db)?;
    let mut rows = stmt.query([generation]).map_err(db)?;
    let mut changed = ChangedSelectors::default();
    while let Some(row) = rows.next().map_err(db)? {
        if let Some(key) = row.get::<_, Option<String>>(0).map_err(db)? {
            changed.keys.insert(key);
        }
        if let Some(candidate) = row.get::<_, Option<String>>(1).map_err(db)? {
            changed.candidates.insert(candidate);
        }
    }
    Ok(changed)
}
