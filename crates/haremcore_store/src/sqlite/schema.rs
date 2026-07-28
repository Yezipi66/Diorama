//! Schema definition and hand-managed `PRAGMA user_version` migration (D4).

use rusqlite::Connection;

use super::StoreError;

/// The current on-disk schema version. `0` = empty database, `1` = initial B6b
/// Character Memory schema. HaremCore release v0.0.1 ships schema version `1`.
pub const SCHEMA_VERSION: i64 = 1;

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

/// Ensure the connection's database is migrated to [`SCHEMA_VERSION`].
///
/// Reads `PRAGMA user_version`; version `0` applies the v1 schema atomically and
/// stamps the version; version `1` is a no-op; any other value is an unsupported
/// on-disk schema (no downgrade/legacy support, D4).
pub(super) fn ensure_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;

    match current {
        v if v == SCHEMA_VERSION => Ok(()),
        0 => {
            let tx = conn
                .transaction()
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            // Re-check inside the write transaction to avoid a migration race.
            let inner: i64 = tx
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            if inner == 0 {
                tx.execute_batch(SCHEMA_V1)
                    .map_err(|e| StoreError::Migration(e.to_string()))?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                    .map_err(|e| StoreError::Migration(e.to_string()))?;
            }
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
            Ok(())
        }
        other => Err(StoreError::Migration(format!(
            "unsupported on-disk schema version {other}; expected {SCHEMA_VERSION}"
        ))),
    }
}
