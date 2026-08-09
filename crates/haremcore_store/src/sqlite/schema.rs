//! Schema definition and hand-managed `PRAGMA user_version` migration (D4).

use rusqlite::Connection;

use super::StoreError;

/// The current on-disk schema version. `0` = empty database, `1` = initial B6b
/// Character Memory schema, `2` = additive semantic mapping metadata table.
pub const SCHEMA_VERSION: i64 = 2;

/// Initial (v1) schema. Structured columns for identity/content/status (D6);
/// nested collections and idempotency replay evidence held as canonical JSON.
/// `ON DELETE RESTRICT` everywhere — B6b never hard-deletes (soft-delete only).
const SCHEMA_V1: &str = "\
CREATE TABLE id_counters (
    kind  TEXT NOT NULL PRIMARY KEY,
    value INTEGER NOT NULL
) STRICT;

CREATE TABLE batches (
    id              TEXT NOT NULL PRIMARY KEY,
    idempotency_key TEXT NOT NULL UNIQUE,
    input_json      TEXT NOT NULL
) STRICT;

CREATE TABLE proposals (
    id             TEXT NOT NULL PRIMARY KEY,
    batch          TEXT NOT NULL REFERENCES batches(id) ON DELETE RESTRICT,
    session        TEXT NOT NULL,
    character      TEXT NOT NULL,
    content_body   TEXT NOT NULL,
    content_schema INTEGER NOT NULL,
    cites_json     TEXT NOT NULL,
    status_kind    TEXT NOT NULL,
    status_memory  TEXT,
    status_reason  TEXT
) STRICT;
CREATE INDEX idx_proposals_scope ON proposals(session, character);
CREATE INDEX idx_proposals_batch ON proposals(batch);

CREATE TABLE memories (
    id                  TEXT NOT NULL PRIMARY KEY,
    session             TEXT NOT NULL,
    character           TEXT NOT NULL,
    status              TEXT NOT NULL,
    head                TEXT NOT NULL,
    write_authority     TEXT NOT NULL,
    recipient_authority TEXT NOT NULL,
    origin_kind         TEXT NOT NULL,
    origin_ref          TEXT NOT NULL,
    sources_json        TEXT NOT NULL
) STRICT;
CREATE INDEX idx_memories_scope ON memories(session, character);

CREATE TABLE revisions (
    id              TEXT NOT NULL PRIMARY KEY,
    memory          TEXT NOT NULL REFERENCES memories(id) ON DELETE RESTRICT,
    effective_label INTEGER,
    archive_label   TEXT,
    parent          TEXT,
    content_body    TEXT NOT NULL,
    content_schema  INTEGER NOT NULL,
    seq             INTEGER NOT NULL,
    authority       TEXT NOT NULL
) STRICT;
CREATE INDEX idx_revisions_memory ON revisions(memory);

CREATE TABLE force_keys (
    key          TEXT NOT NULL PRIMARY KEY,
    request_json TEXT NOT NULL,
    result_json  TEXT NOT NULL
) STRICT;

CREATE TABLE archive_counts (
    memory TEXT NOT NULL,
    label  INTEGER NOT NULL,
    count  INTEGER NOT NULL,
    PRIMARY KEY (memory, label)
) STRICT;

CREATE TABLE changes (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    session    TEXT NOT NULL,
    character  TEXT NOT NULL,
    event_json TEXT NOT NULL
) STRICT;

INSERT INTO id_counters(kind, value) VALUES
    ('batch', 0), ('proposal', 0), ('memory', 0), ('revision', 0), ('seq', 0);
";

/// Additive v2 schema for the frozen Persistence Slice 1 semantic mapping
/// metadata contract. Ownership, provenance, active state, timestamps, payload
/// paths, and vector bytes remain outside this table.
const SCHEMA_V2: &str = "\
CREATE TABLE semantic_mappings (
    revision_id    TEXT    NOT NULL,
    contract_id    TEXT    NOT NULL,
    vector_key     TEXT    NOT NULL UNIQUE,
    content_sha256 BLOB    NOT NULL,
    dimension      INTEGER NOT NULL,
    PRIMARY KEY (revision_id, contract_id),
    FOREIGN KEY (revision_id) REFERENCES revisions(id) ON DELETE RESTRICT,
    CHECK (
        length(contract_id) = 64
        AND contract_id NOT GLOB '*[^0-9a-f]*'
    ),
    CHECK (
        length(vector_key) = 64
        AND vector_key NOT GLOB '*[^0-9a-f]*'
    ),
    CHECK (
        typeof(content_sha256) = 'blob'
        AND length(content_sha256) = 32
    ),
    CHECK (dimension >= 0 AND dimension <= 4294967295)
) STRICT;
";

/// Ensure the connection's database is migrated to [`SCHEMA_VERSION`].
///
/// Supported paths are `0 -> 2`, `1 -> 2`, and `2 -> 2` (no-op). A fresh
/// database applies v1 and v2 inside one transaction and is stamped as v2 only
/// after both stages succeed. Existing v1 databases apply only the additive v2
/// stage. Any other version is unsupported (no downgrade/legacy support, D4).
pub(super) fn ensure_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;

    match current {
        v if v == SCHEMA_VERSION => Ok(()),
        0 | 1 => {
            let tx = conn
                .transaction()
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            // Re-check inside the write transaction to avoid a migration race.
            let inner: i64 = tx
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            match inner {
                0 => {
                    tx.execute_batch(SCHEMA_V1)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                    tx.execute_batch(SCHEMA_V2)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                }
                1 => {
                    tx.execute_batch(SCHEMA_V2)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                }
                v if v == SCHEMA_VERSION => {}
                other => {
                    return Err(StoreError::Migration(format!(
                        "unsupported on-disk schema version {other}; expected {SCHEMA_VERSION}"
                    )));
                }
            }
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
            Ok(())
        }
        other => Err(StoreError::Migration(format!(
            "unsupported on-disk schema version {other}; expected {SCHEMA_VERSION}"
        ))),
    }
}
