//! Persistent, domain-generated id source (D3).
//!
//! Ids are minted by transactionally incrementing a dedicated counter row — not
//! by scanning data tables for a maximum (no read-max-first) — so they stay
//! unique across process restarts and safe under SQLite's serialized writes.
//! The string shape mirrors [`dio_core::memory::SequentialMemoryIds`]
//! (`"{prefix}B-{n}"`, `P`, `M`, `R`) so a fresh persistent store and the pure
//! in-memory repository produce the same id sequence in contract-parity tests.

use dio_core::memory::{MemoryId, MemoryProposalId, MemoryResult, RecorderBatchId, RevisionId};
use dio_core::transcript::TurnId;
use rusqlite::{params, Connection};

use super::be;

/// Increment and read the named counter, returning the raw value.
fn bump_counter(conn: &Connection, kind: &str) -> MemoryResult<i64> {
    conn.execute(
        "UPDATE id_counters SET value = value + 1 WHERE kind = ?1",
        params![kind],
    )
    .map_err(be)?;
    conn.query_row(
        "SELECT value FROM id_counters WHERE kind = ?1",
        params![kind],
        |row| row.get(0),
    )
    .map_err(be)
}

/// Increment and read the named counter, returning the formatted id string.
fn next_counter(conn: &Connection, kind: &str, prefix: &str, letter: char) -> MemoryResult<String> {
    let value = bump_counter(conn, kind)?;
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

/// Mint the next turn id (`"{prefix}T-{n}"`).
///
/// Deliberately the same counter mechanism as the four ids above rather than
/// `MAX(seq) + 1` over `turns`: the transcript is the one table that will be
/// appended to on every single exchange, and a read-max-first would hand two
/// concurrent appends the same id.
///
/// Returns the append stamp alongside the id, both taken from the **same**
/// counter read: deriving one from the other later (by parsing the id, or by a
/// second counter) is how id order and append order start disagreeing.
pub(super) fn next_turn(conn: &Connection, prefix: &str) -> MemoryResult<(TurnId, i64)> {
    let value = bump_counter(conn, "turn")?;
    Ok((TurnId::new(format!("{prefix}T-{value}")), value))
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
