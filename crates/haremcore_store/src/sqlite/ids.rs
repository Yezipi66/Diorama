//! Persistent, domain-generated id source (D3).
//!
//! Ids are minted by transactionally incrementing a dedicated counter row — not
//! by scanning data tables for a maximum (no read-max-first) — so they stay
//! unique across process restarts and safe under SQLite's serialized writes.
//! The string shape mirrors [`haremcore_core::memory::SequentialMemoryIds`]
//! (`"{prefix}B-{n}"`, `P`, `M`, `R`) so a fresh persistent store and the pure
//! in-memory repository produce the same id sequence in contract-parity tests.

use haremcore_core::memory::{
    MemoryId, MemoryProposalId, MemoryResult, RecorderBatchId, RevisionId,
};
use rusqlite::{params, Connection};

use super::be;

/// Increment and read the named counter, returning the formatted id string.
fn next_counter(conn: &Connection, kind: &str, prefix: &str, letter: char) -> MemoryResult<String> {
    conn.execute(
        "UPDATE id_counters SET value = value + 1 WHERE kind = ?1",
        params![kind],
    )
    .map_err(be)?;
    let value: i64 = conn
        .query_row(
            "SELECT value FROM id_counters WHERE kind = ?1",
            params![kind],
            |row| row.get(0),
        )
        .map_err(be)?;
    Ok(format!("{prefix}{letter}-{value}"))
}

pub(super) fn next_batch(conn: &Connection, prefix: &str) -> MemoryResult<RecorderBatchId> {
    Ok(RecorderBatchId::new(next_counter(
        conn, "batch", prefix, 'B',
    )?))
}

pub(super) fn next_proposal(conn: &Connection, prefix: &str) -> MemoryResult<MemoryProposalId> {
    Ok(MemoryProposalId::new(next_counter(
        conn, "proposal", prefix, 'P',
    )?))
}

pub(super) fn next_memory(conn: &Connection, prefix: &str) -> MemoryResult<MemoryId> {
    Ok(MemoryId::new(next_counter(conn, "memory", prefix, 'M')?))
}

pub(super) fn next_revision(conn: &Connection, prefix: &str) -> MemoryResult<RevisionId> {
    Ok(RevisionId::new(next_counter(
        conn, "revision", prefix, 'R',
    )?))
}

/// The next monotonic logical sequence stamp (creation order for revisions).
pub(super) fn next_seq(conn: &Connection) -> MemoryResult<u64> {
    conn.execute(
        "UPDATE id_counters SET value = value + 1 WHERE kind = 'seq'",
        [],
    )
    .map_err(be)?;
    let value: i64 = conn
        .query_row(
            "SELECT value FROM id_counters WHERE kind = 'seq'",
            [],
            |row| row.get(0),
        )
        .map_err(be)?;
    Ok(value as u64)
}
