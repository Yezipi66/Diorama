//! Schema definition and hand-managed `PRAGMA user_version` migration (D4).

use rusqlite::Connection;

use super::StoreError;

/// The current on-disk schema version. `0` = empty database, `1` = initial B6b
/// Character Memory schema, `2` = additive semantic mapping metadata table,
/// `3` = additive retrieval category anchors on content-bearing rows.
pub const SCHEMA_VERSION: i64 = 3;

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

/// Additive v3 schema: retrieval **category anchors** on the two content-bearing
/// tables.
///
/// Anchors are stored space-delimited (`"体质 眷属"`), which is legal because a
/// category may not itself contain whitespace — the domain type rejects that,
/// so the encoding is unambiguous without JSON. The empty string means "no
/// categories", and that is a *real* value, not a null: an unsure writer is
/// required to assign none, since a wrong category measured worse than no
/// category at all.
///
/// `DEFAULT ''` is what makes this migration free: every pre-existing row
/// becomes "no categories" with no backfill pass and no rewrite, and because an
/// empty anchor prefix is the empty string, those rows also embed
/// byte-identically to how they did before this column existed.
///
/// `STRICT` tables accept only `TEXT/INTEGER/REAL/BLOB/ANY`, hence `TEXT`.
const SCHEMA_V3: &str = "\
ALTER TABLE proposals ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
ALTER TABLE revisions ADD COLUMN content_categories TEXT NOT NULL DEFAULT '';
";

/// Ensure the connection's database is migrated to [`SCHEMA_VERSION`].
///
/// Supported paths are `0 -> 3`, `1 -> 3`, `2 -> 3`, and `3 -> 3` (no-op). Stages
/// are applied **cumulatively** inside one transaction and `user_version` is
/// stamped only after every stage succeeds, so an interrupted migration leaves
/// the database at its previous version rather than half-upgraded. Any other
/// version is unsupported (no downgrade/legacy support, D4).
pub(super) fn ensure_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| StoreError::Sqlite(e.to_string()))?;

    // Ranges are expressed against `SCHEMA_VERSION` rather than a literal
    // `0..=2`: adding a v4 must mean appending one stage below, never editing
    // these match arms. A literal here would silently exclude v3 databases from
    // the upgrade path the day `SCHEMA_VERSION` becomes 4.
    match current {
        v if v == SCHEMA_VERSION => Ok(()),
        v if (0..SCHEMA_VERSION).contains(&v) => {
            let tx = conn
                .transaction()
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            // Re-check inside the write transaction to avoid a migration race.
            let inner: i64 = tx
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            match inner {
                v if v == SCHEMA_VERSION => {}
                inner if (0..SCHEMA_VERSION).contains(&inner) => {
                    // Cumulative: each stage runs iff the database predates it.
                    // Adding a v4 later means appending one line here, not
                    // editing the arms above.
                    if inner < 1 {
                        tx.execute_batch(SCHEMA_V1)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 2 {
                        tx.execute_batch(SCHEMA_V2)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    if inner < 3 {
                        tx.execute_batch(SCHEMA_V3)
                            .map_err(|e| StoreError::Migration(e.to_string()))?;
                    }
                    tx.pragma_update(None, "user_version", SCHEMA_VERSION)
                        .map_err(|e| StoreError::Migration(e.to_string()))?;
                }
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
