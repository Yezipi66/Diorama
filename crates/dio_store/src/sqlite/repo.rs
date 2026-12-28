//! The SQLite [`CharacterMemoryRepository`] implementation — a faithful,
//! transactional port of the in-memory reference logic.
//!
//! Every mutating operation runs in a single `IMMEDIATE` transaction that also
//! appends its retrieval-sync change event, so the state mutation and the
//! repository-derived scoped event commit atomically (DP-B). Reads return owned
//! snapshots (CR-1) and never touch the change log.

use dio_core::memory::extraction::{bind_proposal, ExtractionPass, ExtractionReceipt, TurnSeq};
use dio_core::memory::{
    validate_authority_combo, ActiveMemoryHead, ActiveMemoryHeadSource, ChangeCursor,
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    ForceWriteResult, GameTime, GateDecision, GateOutcome, LogicalSeq, MemoryChangeEvent,
    MemoryContent, MemoryError, MemoryId, MemoryNotification, MemoryOrigin, MemoryProposalId,
    MemoryRecord, MemoryResult, MemoryStatus, NewProposal, NewRevision, PromoteResult,
    ProposalRecord, ProposalStatus, RecipientAuthority, RecorderBatchId, RecorderBatchInput,
    RejectionReason, Revision, RevisionId, RevisionLabel, SubjectRef, WriteAuthority,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::state_journal::{self, StateActor, StateSource, T_MEMORIES};
use super::{be, codec, ids, SqliteCharacterMemoryRepository};
use serde_json::Value as Json;

const MEM_COLS: &str = "id, session, character, status, head, write_authority, \
    recipient_authority, origin_kind, origin_ref, sources_json";
const PROB_COLS: &str = "id, batch, session, character, content_body, content_schema, \
    content_categories, cites_json, status_kind, status_memory, status_reason, \
    subject_ref, source_excerpt, source_type, write_mode, write_reason, created_at, \
    vocab_version, prompt_version, source_turn";
const REV_COLS: &str = "id, memory, effective_label, archive_label, parent, content_body, \
    content_schema, content_categories, seq, authority, \
    subject_ref, source_excerpt, source_type, write_mode, write_reason, created_at, \
    vocab_version, prompt_version, source_turn";

// ---- Row-writing helpers (used inside a write transaction) ----

fn insert_memory_row(conn: &Connection, rec: &MemoryRecord) -> MemoryResult<()> {
    let (origin_kind, origin_ref) = codec::origin_cols(&rec.origin);
    conn.execute(
        "INSERT INTO memories (id, session, character, status, head, write_authority, \
         recipient_authority, origin_kind, origin_ref, sources_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            rec.id.as_str(),
            rec.scope.session().as_str(),
            rec.scope.character().as_str(),
            codec::memory_status_to_str(rec.status)?,
            rec.head.as_str(),
            codec::write_authority_to_str(rec.write_authority)?,
            codec::recipient_authority_to_str(rec.recipient_authority)?,
            origin_kind,
            origin_ref,
            codec::json(&rec.sources)?,
        ],
    )
    .map_err(be)?;
    Ok(())
}

fn insert_revision_row(conn: &Connection, rev: &Revision) -> MemoryResult<()> {
    conn.execute(
        "INSERT INTO revisions (id, memory, effective_label, archive_label, parent, \
         content_body, content_schema, content_categories, seq, authority, \
         subject_ref, source_excerpt, source_type, write_mode, write_reason, created_at, \
         vocab_version, prompt_version, source_turn) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
         ?18, ?19)",
        params![
            rev.id.as_str(),
            rev.memory.as_str(),
            rev.effective_label.map(|l| l.value() as i64),
            rev.archive_label.clone(),
            rev.parent.as_ref().map(|p| p.as_str().to_string()),
            rev.content.body,
            rev.content.schema_version,
            rev.content.categories.to_storage(),
            rev.seq.0 as i64,
            codec::write_authority_to_str(rev.authority)?,
            SubjectRef::to_storage(rev.content.subject_ref.as_ref()),
            codec::text_to_col(rev.provenance.source_excerpt.as_ref()),
            rev.provenance.source_type.as_token(),
            rev.provenance.write_mode.as_token(),
            codec::text_to_col(rev.provenance.write_reason.as_ref()),
            GameTime::to_storage(rev.provenance.created_at.as_ref()),
            codec::version_to_col(rev.provenance.vocab_version),
            codec::version_to_col(rev.provenance.prompt_version),
            codec::turn_to_col(rev.provenance.source_turn.as_ref()),
        ],
    )
    .map_err(be)?;
    Ok(())
}

/// Append a change event, deriving its scope columns from the event itself
/// (DP-B: repository-derived, never caller-supplied).
fn push_change(conn: &Connection, event: &MemoryChangeEvent) -> MemoryResult<()> {
    let (session, character) = codec::event_scope_cols(event)?;
    conn.execute(
        "INSERT INTO changes (session, character, event_json) VALUES (?1, ?2, ?3)",
        params![session, character, codec::json(event)?],
    )
    .map_err(be)?;
    Ok(())
}

/// Monotonic per-`(memory, label)` supersession counter (mirrors the in-memory
/// `archive_counts`), returning the new count.
fn bump_archive(conn: &Connection, memory: &str, label: i64) -> MemoryResult<i64> {
    conn.execute(
        "INSERT INTO archive_counts (memory, label, count) VALUES (?1, ?2, 1) \
         ON CONFLICT(memory, label) DO UPDATE SET count = count + 1",
        params![memory, label],
    )
    .map_err(be)?;
    conn.query_row(
        "SELECT count FROM archive_counts WHERE memory = ?1 AND label = ?2",
        params![memory, label],
        |row| row.get(0),
    )
    .map_err(be)
}

// ---- State journal (v48, contract §5.3 point 3) ----
//
// Every write to a memory row appends one journal entry whose value is the row's
// `{head, status}` pair: a whole write is the unit a deleted turn retracts.
// Sources are derived from what the write already carries — a proposal's cites,
// a force write's sources, a revision's `provenance.source_turn` and
// `evidence` — keeping only ids that are real turns of the memory's session.
// Idempotency keys and other synthetic ids drop out, so a hand write in the UI
// or a `/remember` has no source and is never retracted by deleting turns.

/// The journal value of a memory row.
fn memory_value(head: &str, status: MemoryStatus) -> MemoryResult<Json> {
    Ok(serde_json::json!({
        "head": head,
        "status": codec::memory_status_to_str(status)?,
    }))
}

/// Who wrote it, from the authority and whether any real turn backs it.
///
/// `Lazy` is the extraction path (a background pass over an evidence window).
/// A force tier backed by a turn is the character's own write (【记】, a
/// chapter's per-view write); one backed by no turn is the owner's.
fn memory_actor(authority: WriteAuthority, turns: &[String]) -> StateActor {
    match authority {
        WriteAuthority::Lazy => StateActor::Bg,
        _ if turns.is_empty() => StateActor::User,
        _ => StateActor::SelfWrite,
    }
}

/// Append one journal entry for a memory write inside the write transaction.
#[allow(clippy::too_many_arguments)]
fn journal_memory(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    memory: &str,
    before: Option<Json>,
    after: Option<Json>,
    actor: Option<StateActor>,
    authority: WriteAuthority,
    candidates: &[String],
) -> MemoryResult<()> {
    let turns = state_journal::existing_turns(tx, Some(session), candidates).map_err(be)?;
    let actor = actor.unwrap_or_else(|| memory_actor(authority, &turns));
    state_journal::append_row(
        tx,
        session,
        T_MEMORIES,
        memory,
        before.as_ref(),
        after.as_ref(),
        &StateSource::new(actor, turns),
    )
    .map_err(be)?;
    Ok(())
}

fn sql_err(e: MemoryError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::other(e.to_string())))
}

/// The journal value a memory row holds now; `None` when there is no such row.
pub(super) fn read_memory_value(conn: &Connection, memory: &str) -> rusqlite::Result<Option<Json>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT head, status FROM memories WHERE id = ?1",
            params![memory],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(head, status)| serde_json::json!({ "head": head, "status": status })))
}

/// Write a recomputed journal value back onto a memory row (retract / restore).
///
/// `None` = the row did not exist before its first journaled write, so the
/// memory is soft-deleted (the row stays: restoring the turn brings it back).
/// Revisions only journaled by retracted writes lose their effective label
/// (archived as `retracted_<n>_rev<label>`); a revision a live write points at
/// again gets its label back (the old number when free, else the next one).
/// Retrieval follows `memories.head` and reads vectors by revision id, so no
/// re-embedding is needed: the head simply points at a revision whose vector is
/// already keyed by its own id. A change event is appended for each move so
/// retrieval-sync consumers see it.
pub(super) fn apply_memory_value(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    memory: &str,
    want: Option<&Json>,
) -> rusqlite::Result<()> {
    let id = MemoryId::new(memory);
    let Some((status, head, scope)) = load_memory_core(tx, &id).map_err(sql_err)? else {
        return Ok(());
    };
    let (mut want_head, want_status) = match want {
        Some(v) => {
            let h = v
                .get("head")
                .and_then(Json::as_str)
                .map(RevisionId::new)
                .unwrap_or_else(|| head.clone());
            let st = match v.get("status").and_then(Json::as_str) {
                Some(s) => codec::memory_status_from_str(s).map_err(sql_err)?,
                None => MemoryStatus::Active,
            };
            (h, st)
        }
        None => (head.clone(), MemoryStatus::SoftDeleted),
    };
    let belongs: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM revisions WHERE id = ?1 AND memory = ?2)",
        params![want_head.as_str(), memory],
        |r| r.get(0),
    )?;
    if !belongs {
        want_head = head.clone();
    }

    // Labels: archive what only retracted writes produced, restore what a live
    // write points at again.
    let (mut live, dead) = state_journal::memory_heads(tx, session, memory)?;
    if !live.iter().any(|h| h == want_head.as_str()) && want.is_some() {
        live.push(want_head.as_str().to_string());
    }
    for rev in &dead {
        if rev == want_head.as_str() && want.is_some() {
            continue;
        }
        let label: Option<i64> = tx
            .query_row(
                "SELECT effective_label FROM revisions WHERE id = ?1 AND memory = ?2",
                params![rev, memory],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let Some(label) = label else { continue };
        let n = bump_archive(tx, memory, label).map_err(sql_err)?;
        tx.execute(
            "UPDATE revisions SET effective_label = NULL, archive_label = ?1 WHERE id = ?2",
            params![format!("retracted_{n}_rev{label}"), rev],
        )?;
    }
    for rev in &live {
        let row: Option<(Option<i64>, Option<String>)> = tx
            .query_row(
                "SELECT effective_label, archive_label FROM revisions WHERE id = ?1 AND memory = ?2",
                params![rev, memory],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((None, Some(archive))) = row else {
            continue;
        };
        if !archive.starts_with("retracted_") {
            continue;
        }
        let wanted: Option<i64> = archive
            .rsplit_once("_rev")
            .and_then(|(_, n)| n.parse().ok());
        let taken = |l: i64| -> rusqlite::Result<bool> {
            tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM revisions WHERE memory = ?1 AND effective_label = ?2)",
                params![memory, l],
                |r| r.get(0),
            )
        };
        let label = match wanted {
            Some(l) if !taken(l)? => l,
            _ => tx.query_row(
                "SELECT COALESCE(MAX(effective_label), 0) + 1 FROM revisions WHERE memory = ?1",
                params![memory],
                |r| r.get(0),
            )?,
        };
        tx.execute(
            "UPDATE revisions SET effective_label = ?1, archive_label = NULL WHERE id = ?2",
            params![label, rev],
        )?;
    }

    if want_head != head || want_status != status {
        tx.execute(
            "UPDATE memories SET head = ?1, status = ?2 WHERE id = ?3",
            params![
                want_head.as_str(),
                codec::memory_status_to_str(want_status).map_err(sql_err)?,
                memory
            ],
        )?;
    }
    if want_head != head {
        push_change(
            tx,
            &MemoryChangeEvent::EffectiveRevisionChanged {
                memory: id.clone(),
                scope: scope.clone(),
                current_revision: want_head.clone(),
            },
        )
        .map_err(sql_err)?;
    }
    if want_status != status {
        let event = match want_status {
            MemoryStatus::SoftDeleted => Some(MemoryChangeEvent::SoftDeleted {
                memory: id.clone(),
                scope: scope.clone(),
            }),
            MemoryStatus::Deprecated => Some(MemoryChangeEvent::Deprecated {
                memory: id.clone(),
                scope: scope.clone(),
            }),
            MemoryStatus::Active => Some(MemoryChangeEvent::Reactivated {
                memory: id.clone(),
                scope: scope.clone(),
            }),
            #[allow(unreachable_patterns)]
            _ => None,
        };
        if let Some(event) = event {
            push_change(tx, &event).map_err(sql_err)?;
        }
    }
    Ok(())
}

/// Core mutable fields of a memory row: `(status, head, scope)`.
fn load_memory_core(
    conn: &Connection,
    id: &MemoryId,
) -> MemoryResult<Option<(MemoryStatus, RevisionId, CharacterMemoryScope)>> {
    let row = conn
        .query_row(
            "SELECT status, head, session, character FROM memories WHERE id = ?1",
            params![id.as_str()],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .map_err(be)?;
    match row {
        None => Ok(None),
        Some((status, head, session, character)) => Ok(Some((
            codec::memory_status_from_str(&status)?,
            RevisionId::new(head),
            codec::scope_from(&session, &character)?,
        ))),
    }
}

/// The body of [`CharacterMemoryRepository::record_batch`] **without** the
/// transaction, so a caller that already holds one can run it inside theirs.
///
/// Split out rather than copied. `record_extraction` needs this exact logic
/// under its own transaction, and a second copy of "is this key a replay or a
/// conflict?" is the kind of duplicate that stays correct right up until one of
/// the two is fixed.
///
/// The conflict path no longer commits before returning the error the way the
/// standalone method did; it wrote nothing either way, so rolling back is the
/// same outcome reached more honestly.
fn record_batch_in(
    conn: &Connection,
    prefix: &str,
    input: &RecorderBatchInput,
) -> MemoryResult<RecorderBatchId> {
    let key = input.idempotency_key.as_str();
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT id, input_json FROM batches WHERE idempotency_key = ?1",
            params![key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(be)?;
    let input_json = codec::batch_input_to_json(input)?;
    if let Some((id, stored_json)) = existing {
        if stored_json == input_json {
            return Ok(RecorderBatchId::new(id));
        }
        return Err(MemoryError::IdempotencyConflict);
    }
    let id = ids::next_batch(conn, prefix)?;
    conn.execute(
        "INSERT INTO batches (id, idempotency_key, input_json) VALUES (?1, ?2, ?3)",
        params![id.as_str(), key, input_json],
    )
    .map_err(be)?;
    Ok(id)
}

/// The body of [`CharacterMemoryRepository::insert_proposal`] **without** the
/// transaction, including the full G2 validation.
///
/// Same reason as [`record_batch_in`]: `record_extraction` must apply G2 to
/// every proposal it files, and G2 is the rule that decides whether a memory
/// may enter a character's head at all. Two copies of it is two answers to that
/// question.
fn insert_proposal_in(
    conn: &Connection,
    prefix: &str,
    proposal: NewProposal,
) -> MemoryResult<MemoryProposalId> {
    let batch_json: Option<String> = conn
        .query_row(
            "SELECT input_json FROM batches WHERE id = ?1",
            params![proposal.batch.as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(be)?;
    let Some(batch_json) = batch_json else {
        return Err(MemoryError::UnknownBatch {
            batch: proposal.batch.clone(),
        });
    };
    let batch_input = codec::batch_input_from_json(&batch_json)?;
    if proposal.cites.is_empty() {
        return Err(MemoryError::UnknownSource);
    }
    if !proposal.content.is_storable() {
        return Err(MemoryError::Unstorable);
    }
    for cite in &proposal.cites {
        if !batch_input.sources.contains(cite) {
            return Err(MemoryError::UnknownSource);
        }
        // Knowledge visibility authorizes the CHARACTER (R2); the trusted
        // caller bound the target Session into `proposal.scope`.
        if !batch_input.is_authorized(cite, &proposal.scope.character) {
            return Err(MemoryError::UnauthorizedOwner {
                owner: proposal.scope.character.clone(),
            });
        }
    }
    let id = ids::next_proposal(conn, prefix)?;
    conn.execute(
        "INSERT INTO proposals (id, batch, session, character, content_body, content_schema, \
         content_categories, cites_json, status_kind, status_memory, status_reason, \
         subject_ref, source_excerpt, source_type, write_mode, write_reason, created_at, \
         vocab_version, prompt_version, source_turn) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'PendingGate', NULL, NULL, \
         ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            id.as_str(),
            proposal.batch.as_str(),
            proposal.scope.session().as_str(),
            proposal.scope.character().as_str(),
            proposal.content.body,
            proposal.content.schema_version,
            proposal.content.categories.to_storage(),
            codec::json(&proposal.cites)?,
            SubjectRef::to_storage(proposal.content.subject_ref.as_ref()),
            codec::text_to_col(proposal.provenance.source_excerpt.as_ref()),
            proposal.provenance.source_type.as_token(),
            proposal.provenance.write_mode.as_token(),
            codec::text_to_col(proposal.provenance.write_reason.as_ref()),
            GameTime::to_storage(proposal.provenance.created_at.as_ref()),
            codec::version_to_col(proposal.provenance.vocab_version),
            codec::version_to_col(proposal.provenance.prompt_version),
            codec::turn_to_col(proposal.provenance.source_turn.as_ref()),
        ],
    )
    .map_err(be)?;
    Ok(id)
}

/// Read one scope's extraction watermark inside an existing connection.
fn watermark_in(conn: &Connection, scope: &CharacterMemoryScope) -> MemoryResult<Option<TurnSeq>> {
    let through: Option<i64> = conn
        .query_row(
            "SELECT through FROM extraction_watermarks WHERE session = ?1 AND character = ?2",
            params![scope.session().as_str(), scope.character().as_str()],
            |r| r.get(0),
        )
        .optional()
        .map_err(be)?;
    Ok(through.map(|v| TurnSeq::new(v as u64)))
}

fn memory_exists(conn: &Connection, id: &MemoryId) -> MemoryResult<bool> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM memories WHERE id = ?1",
            params![id.as_str()],
            |r| r.get(0),
        )
        .map_err(be)?;
    Ok(n > 0)
}

impl CharacterMemoryRepository for SqliteCharacterMemoryRepository {
    fn record_batch(&mut self, input: RecorderBatchInput) -> MemoryResult<RecorderBatchId> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let id = record_batch_in(&tx, &self.prefix, &input)?;
        tx.commit().map_err(be)?;
        Ok(id)
    }

    fn insert_proposal(&mut self, proposal: NewProposal) -> MemoryResult<MemoryProposalId> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let id = insert_proposal_in(&tx, &self.prefix, proposal)?;
        tx.commit().map_err(be)?;
        Ok(id)
    }

    fn extraction_watermark(&self, scope: &CharacterMemoryScope) -> MemoryResult<Option<TurnSeq>> {
        let conn = self.conn()?;
        watermark_in(&conn, scope)
    }

    fn record_extraction(&mut self, pass: ExtractionPass) -> MemoryResult<ExtractionReceipt> {
        let ExtractionPass {
            scope,
            through,
            batch: batch_input,
            proposals: raws,
        } = pass;
        let mut conn = self.conn()?;
        // One `IMMEDIATE` transaction spans the batch row, every proposal
        // row, and the watermark update. That is the whole point of this method
        // existing: split across calls, a crash between the proposals and the
        // watermark either files every memory twice on the next run or loses
        // them with nothing left to show that they are missing.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let existing = watermark_in(&tx, &scope)?;
        if let Some(mark) = existing.filter(|mark| *mark >= through) {
            return Ok(ExtractionReceipt {
                batch: None,
                proposals: Vec::new(),
                watermark: mark,
                stale: true,
            });
        }
        let batch = record_batch_in(&tx, &self.prefix, &batch_input)?;
        let mut proposals = Vec::with_capacity(raws.len());
        for raw in raws {
            let bound = bind_proposal(&scope, batch.clone(), raw)?;
            proposals.push(insert_proposal_in(&tx, &self.prefix, bound)?);
        }
        tx.execute(
            "INSERT INTO extraction_watermarks (session, character, through) \
             VALUES (?1, ?2, ?3) \
             ON CONFLICT(session, character) DO UPDATE SET through = excluded.through",
            params![
                scope.session().as_str(),
                scope.character().as_str(),
                through.value() as i64,
            ],
        )
        .map_err(be)?;
        tx.commit().map_err(be)?;
        Ok(ExtractionReceipt {
            batch: Some(batch),
            proposals,
            watermark: through,
            stale: false,
        })
    }

    fn proposals_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<ProposalRecord>> {
        let conn = self.conn()?;
        let sql = format!(
            "SELECT {PROB_COLS} FROM proposals WHERE session = ?1 AND character = ?2 ORDER BY id"
        );
        let mut stmt = conn.prepare(&sql).map_err(be)?;
        let raws = stmt
            .query_map(
                params![scope.session().as_str(), scope.character().as_str()],
                codec::row_to_prob_raw,
            )
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;
        raws.into_iter().map(codec::build_proposal).collect()
    }

    fn apply_gate_decision(
        &mut self,
        id: &MemoryProposalId,
        decision: GateDecision,
    ) -> MemoryResult<GateOutcome> {
        match decision {
            GateDecision::Accepted => Ok(GateOutcome::Promoted(self.promote_proposal(id)?)),
            GateDecision::Rejected(reason) => {
                self.reject_proposal(id, reason)?;
                Ok(GateOutcome::Rejected(reason))
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn promote_proposal(&mut self, id: &MemoryProposalId) -> MemoryResult<PromoteResult> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        // Promotion reads the Proposal through the **same** row decoder the
        // ordinary read path uses (`PROB_COLS` -> `row_to_prob_raw` ->
        // `build_proposal`) rather than hand-listing columns into a tuple.
        //
        // This replaced a hand-rolled 8-tuple that had already grown a comment
        // warning that `content_categories` must not be forgotten here. v4 adds
        // eight more columns that must survive the same hop — a subject that
        // silently vanished at exactly the moment a Proposal becomes a Memory
        // would be the worst place to lose it — and a widening tuple is a
        // standing invitation to lose one. Going through the shared decoder
        // makes the omission unrepresentable instead of merely discouraged.
        let sql = format!("SELECT {PROB_COLS} FROM proposals WHERE id = ?1");
        let raw = tx
            .query_row(&sql, params![id.as_str()], codec::row_to_prob_raw)
            .optional()
            .map_err(be)?;
        let Some(raw) = raw else {
            return Err(MemoryError::UnknownProposal {
                proposal: id.clone(),
            });
        };
        let proposal = codec::build_proposal(raw)?;
        let scope = proposal.scope.clone();
        match &proposal.status {
            ProposalStatus::Accepted { memory } => {
                let memory = memory.clone();
                tx.commit().map_err(be)?;
                return Ok(PromoteResult {
                    memory: memory.clone(),
                    notifications: vec![MemoryNotification::Written {
                        memory,
                        scope,
                        source: WriteAuthority::Lazy,
                    }],
                });
            }
            ProposalStatus::Rejected(_) => return Err(MemoryError::InvalidStatusTransition),
            ProposalStatus::PendingGate => {}
        }

        let content = proposal.content.clone();
        // Recorded at intake, when the source turn was still at hand.
        let provenance = proposal.provenance.clone();
        let sources: Vec<_> = proposal.cites.clone();
        let memory_id = ids::next_memory(&tx, &self.prefix)?;
        let rev_id = ids::next_revision(&tx, &self.prefix)?;
        let seq = ids::next_seq(&tx)?;

        let genesis = Revision {
            id: rev_id.clone(),
            effective_label: Some(RevisionLabel::GENESIS),
            archive_label: None,
            memory: memory_id.clone(),
            parent: None,
            content,
            seq: LogicalSeq(seq),
            authority: WriteAuthority::Lazy,
            // Carried across the pending-gate hop, never re-derived here.
            provenance,
        };
        let record = MemoryRecord {
            id: memory_id.clone(),
            scope: scope.clone(),
            status: MemoryStatus::Active,
            head: rev_id.clone(),
            write_authority: WriteAuthority::Lazy,
            recipient_authority: RecipientAuthority::UpstreamKnowledgeVisibility,
            origin: MemoryOrigin::Promoted(id.clone()),
            sources,
        };
        insert_memory_row(&tx, &record)?;
        insert_revision_row(&tx, &genesis)?;
        {
            // v48: the extraction pass's evidence — every cited turn.
            let mut candidates: Vec<String> = record
                .sources
                .iter()
                .map(|c| c.attempt.as_str().to_string())
                .collect();
            if let Some(t) = genesis.provenance.source_turn.as_ref() {
                candidates.push(t.as_str().to_string());
            }
            journal_memory(
                &tx,
                scope.session().as_str(),
                memory_id.as_str(),
                None,
                Some(memory_value(rev_id.as_str(), MemoryStatus::Active)?),
                Some(StateActor::Bg),
                WriteAuthority::Lazy,
                &candidates,
            )?;
        }
        tx.execute(
            "UPDATE proposals SET status_kind = 'Accepted', status_memory = ?1, \
             status_reason = NULL WHERE id = ?2",
            params![memory_id.as_str(), id.as_str()],
        )
        .map_err(be)?;
        push_change(
            &tx,
            &MemoryChangeEvent::Created {
                memory: memory_id.clone(),
                scope: scope.clone(),
                head: rev_id,
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(PromoteResult {
            memory: memory_id.clone(),
            notifications: vec![MemoryNotification::Written {
                memory: memory_id,
                scope,
                source: WriteAuthority::Lazy,
            }],
        })
    }

    fn reject_proposal(
        &mut self,
        id: &MemoryProposalId,
        reason: RejectionReason,
    ) -> MemoryResult<()> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let kind: Option<String> = tx
            .query_row(
                "SELECT status_kind FROM proposals WHERE id = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(be)?;
        let Some(kind) = kind else {
            return Err(MemoryError::UnknownProposal {
                proposal: id.clone(),
            });
        };
        match kind.as_str() {
            "Accepted" => Err(MemoryError::InvalidStatusTransition),
            "Rejected" => {
                tx.commit().map_err(be)?;
                Ok(())
            }
            "PendingGate" => {
                tx.execute(
                    "UPDATE proposals SET status_kind = 'Rejected', status_memory = NULL, \
                     status_reason = ?1 WHERE id = ?2",
                    params![codec::rejection_reason_to_str(reason)?, id.as_str()],
                )
                .map_err(be)?;
                tx.commit().map_err(be)?;
                Ok(())
            }
            other => Err(be(format!("unknown proposal status: {other}"))),
        }
    }

    fn force_write(
        &mut self,
        write: ForceWrite,
        key: ForceWriteIdempotencyKey,
    ) -> MemoryResult<ForceWriteResult> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let existing: Option<(String, String)> = tx
            .query_row(
                "SELECT request_json, result_json FROM force_keys WHERE key = ?1",
                params![key.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(be)?;
        if let Some((request_json, result_json)) = existing {
            let this_request = codec::json(&write)?;
            tx.commit().map_err(be)?;
            if request_json == this_request {
                return codec::unjson(&result_json);
            }
            return Err(MemoryError::IdempotencyConflict);
        }
        validate_authority_combo(
            write.write_authority,
            RecipientAuthority::ExplicitUserForceWrite,
        )?;
        if !write.content.is_storable() {
            return Err(MemoryError::Unstorable);
        }
        let memory_id = ids::next_memory(&tx, &self.prefix)?;
        let rev_id = ids::next_revision(&tx, &self.prefix)?;
        let seq = ids::next_seq(&tx)?;

        let genesis = Revision {
            id: rev_id.clone(),
            effective_label: Some(RevisionLabel::GENESIS),
            archive_label: None,
            memory: memory_id.clone(),
            parent: None,
            content: write.content.clone(),
            seq: LogicalSeq(seq),
            authority: write.write_authority,
            provenance: write.provenance.clone(),
        };
        let record = MemoryRecord {
            id: memory_id.clone(),
            scope: write.scope.clone(),
            status: MemoryStatus::Active,
            head: rev_id.clone(),
            write_authority: write.write_authority,
            recipient_authority: RecipientAuthority::ExplicitUserForceWrite,
            origin: MemoryOrigin::ForceWrite(key.clone()),
            sources: write.sources.clone(),
        };
        insert_memory_row(&tx, &record)?;
        insert_revision_row(&tx, &genesis)?;
        {
            let mut candidates: Vec<String> = write
                .sources
                .iter()
                .map(|c| c.attempt.as_str().to_string())
                .collect();
            if let Some(t) = write.provenance.source_turn.as_ref() {
                candidates.push(t.as_str().to_string());
            }
            journal_memory(
                &tx,
                write.scope.session().as_str(),
                memory_id.as_str(),
                None,
                Some(memory_value(rev_id.as_str(), MemoryStatus::Active)?),
                None,
                write.write_authority,
                &candidates,
            )?;
        }
        push_change(
            &tx,
            &MemoryChangeEvent::Created {
                memory: memory_id.clone(),
                scope: write.scope.clone(),
                head: rev_id,
            },
        )?;
        let result = ForceWriteResult {
            memory: memory_id.clone(),
            notifications: vec![MemoryNotification::Written {
                memory: memory_id,
                scope: write.scope.clone(),
                source: write.write_authority,
            }],
        };
        tx.execute(
            "INSERT INTO force_keys (key, request_json, result_json) VALUES (?1, ?2, ?3)",
            params![key.as_str(), codec::json(&write)?, codec::json(&result)?],
        )
        .map_err(be)?;
        tx.commit().map_err(be)?;
        Ok(result)
    }

    fn add_revision(&mut self, id: &MemoryId, revision: NewRevision) -> MemoryResult<RevisionId> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let Some((status, head_id, scope)) = load_memory_core(&tx, id)? else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        if status != MemoryStatus::Active {
            return Err(MemoryError::InvalidStatusTransition);
        }
        if !revision.content.is_storable() {
            return Err(MemoryError::Unstorable);
        }
        // The next label is one past the greatest effective label rather than
        // past the head's. Outside the journal the two are the same (a rollback
        // archives everything above its target); after a retraction moved the
        // head back, a later revision can still hold a label until the journal
        // archives it, and reusing that number would give two revisions one
        // label.
        let max_eff: Option<i64> = tx
            .query_row(
                "SELECT MAX(effective_label) FROM revisions WHERE memory = ?1",
                params![id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(be)?
            .flatten();
        let new_label = RevisionLabel(max_eff.unwrap_or(1) as u32).next();
        let before_head = head_id.as_str().to_string();
        let mut candidates: Vec<String> = revision
            .evidence
            .iter()
            .map(|t| t.as_str().to_string())
            .collect();
        if let Some(t) = revision.provenance.source_turn.as_ref() {
            candidates.push(t.as_str().to_string());
        }
        let authority = revision.authority;
        let new_id = ids::next_revision(&tx, &self.prefix)?;
        let seq = ids::next_seq(&tx)?;
        let new_rev = Revision {
            id: new_id.clone(),
            effective_label: Some(new_label),
            archive_label: None,
            memory: id.clone(),
            parent: Some(head_id),
            content: revision.content,
            seq: LogicalSeq(seq),
            authority: revision.authority,
            provenance: revision.provenance,
        };
        insert_revision_row(&tx, &new_rev)?;
        tx.execute(
            "UPDATE memories SET head = ?1 WHERE id = ?2",
            params![new_id.as_str(), id.as_str()],
        )
        .map_err(be)?;
        journal_memory(
            &tx,
            scope.session().as_str(),
            id.as_str(),
            Some(memory_value(&before_head, status)?),
            Some(memory_value(new_id.as_str(), status)?),
            None,
            authority,
            &candidates,
        )?;
        push_change(
            &tx,
            &MemoryChangeEvent::RevisionAdded {
                memory: id.clone(),
                scope,
                revision: new_id.clone(),
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(new_id)
    }

    fn rollback_to(&mut self, id: &MemoryId, to: &RevisionId) -> MemoryResult<()> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let Some((status, old_head, scope)) = load_memory_core(&tx, id)? else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        if status != MemoryStatus::Active {
            return Err(MemoryError::InvalidStatusTransition);
        }
        let target_label: Option<i64> = tx
            .query_row(
                "SELECT effective_label FROM revisions WHERE id = ?1 AND memory = ?2",
                params![to.as_str(), id.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(be)?
            .flatten();
        let Some(target_num) = target_label else {
            return Err(MemoryError::InvalidRollbackTarget { target: to.clone() });
        };
        let supersede: Vec<(String, i64)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, effective_label FROM revisions \
                     WHERE memory = ?1 AND effective_label IS NOT NULL AND effective_label > ?2",
                )
                .map_err(be)?;
            let rows = stmt
                .query_map(params![id.as_str(), target_num], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                })
                .map_err(be)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(be)?;
            rows
        };
        for (rev_id, label_num) in supersede {
            let n = bump_archive(&tx, id.as_str(), label_num)?;
            let archive_label = format!("invalid_{n}_rev{label_num}");
            tx.execute(
                "UPDATE revisions SET effective_label = NULL, archive_label = ?1 WHERE id = ?2",
                params![archive_label, rev_id],
            )
            .map_err(be)?;
        }
        if old_head.as_str() == to.as_str() {
            tx.commit().map_err(be)?;
            return Ok(());
        }
        tx.execute(
            "UPDATE memories SET head = ?1 WHERE id = ?2",
            params![to.as_str(), id.as_str()],
        )
        .map_err(be)?;
        journal_memory(
            &tx,
            scope.session().as_str(),
            id.as_str(),
            Some(memory_value(old_head.as_str(), status)?),
            Some(memory_value(to.as_str(), status)?),
            Some(StateActor::User),
            WriteAuthority::SlashCommand,
            &[],
        )?;
        push_change(
            &tx,
            &MemoryChangeEvent::EffectiveRevisionChanged {
                memory: id.clone(),
                scope,
                current_revision: to.clone(),
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(())
    }

    fn deprecate_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let Some((status, head, scope)) = load_memory_core(&tx, id)? else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        if status != MemoryStatus::Active {
            return Err(MemoryError::InvalidStatusTransition);
        }
        tx.execute(
            "UPDATE memories SET status = 'Deprecated' WHERE id = ?1",
            params![id.as_str()],
        )
        .map_err(be)?;
        journal_memory(
            &tx,
            scope.session().as_str(),
            id.as_str(),
            Some(memory_value(head.as_str(), status)?),
            Some(memory_value(head.as_str(), MemoryStatus::Deprecated)?),
            Some(StateActor::User),
            WriteAuthority::SlashCommand,
            &[],
        )?;
        push_change(
            &tx,
            &MemoryChangeEvent::Deprecated {
                memory: id.clone(),
                scope,
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(())
    }

    fn soft_delete_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let Some((status, head, scope)) = load_memory_core(&tx, id)? else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        if !matches!(status, MemoryStatus::Active | MemoryStatus::Deprecated) {
            return Err(MemoryError::InvalidStatusTransition);
        }
        tx.execute(
            "UPDATE memories SET status = 'SoftDeleted' WHERE id = ?1",
            params![id.as_str()],
        )
        .map_err(be)?;
        journal_memory(
            &tx,
            scope.session().as_str(),
            id.as_str(),
            Some(memory_value(head.as_str(), status)?),
            Some(memory_value(head.as_str(), MemoryStatus::SoftDeleted)?),
            Some(StateActor::User),
            WriteAuthority::SlashCommand,
            &[],
        )?;
        push_change(
            &tx,
            &MemoryChangeEvent::SoftDeleted {
                memory: id.clone(),
                scope,
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(())
    }

    fn reactivate_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(be)?;
        let Some((status, head, scope)) = load_memory_core(&tx, id)? else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        if status != MemoryStatus::SoftDeleted {
            return Err(MemoryError::InvalidStatusTransition);
        }
        tx.execute(
            "UPDATE memories SET status = 'Active' WHERE id = ?1",
            params![id.as_str()],
        )
        .map_err(be)?;
        journal_memory(
            &tx,
            scope.session().as_str(),
            id.as_str(),
            Some(memory_value(head.as_str(), status)?),
            Some(memory_value(head.as_str(), MemoryStatus::Active)?),
            Some(StateActor::User),
            WriteAuthority::SlashCommand,
            &[],
        )?;
        push_change(
            &tx,
            &MemoryChangeEvent::Reactivated {
                memory: id.clone(),
                scope,
            },
        )?;
        tx.commit().map_err(be)?;
        Ok(())
    }

    fn memory(&self, id: &MemoryId) -> MemoryResult<MemoryRecord> {
        let conn = self.conn()?;
        let sql = format!("SELECT {MEM_COLS} FROM memories WHERE id = ?1");
        let raw = conn
            .query_row(&sql, params![id.as_str()], codec::row_to_mem_raw)
            .optional()
            .map_err(be)?;
        let Some(raw) = raw else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        codec::build_memory(raw)
    }

    fn memories_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<MemoryRecord>> {
        let conn = self.conn()?;
        let sql = format!(
            "SELECT {MEM_COLS} FROM memories WHERE session = ?1 AND character = ?2 ORDER BY id"
        );
        let mut stmt = conn.prepare(&sql).map_err(be)?;
        let raws = stmt
            .query_map(
                params![scope.session().as_str(), scope.character().as_str()],
                codec::row_to_mem_raw,
            )
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;
        raws.into_iter().map(codec::build_memory).collect()
    }

    fn effective_revisions(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>> {
        let conn = self.conn()?;
        if !memory_exists(&conn, id)? {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        }
        let sql = format!(
            "SELECT {REV_COLS} FROM revisions \
             WHERE memory = ?1 AND effective_label IS NOT NULL ORDER BY seq"
        );
        let mut stmt = conn.prepare(&sql).map_err(be)?;
        let raws = stmt
            .query_map(params![id.as_str()], codec::row_to_rev_raw)
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;
        raws.into_iter().map(codec::build_revision).collect()
    }

    fn revision_history(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>> {
        let conn = self.conn()?;
        if !memory_exists(&conn, id)? {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        }
        let sql = format!("SELECT {REV_COLS} FROM revisions WHERE memory = ?1 ORDER BY seq");
        let mut stmt = conn.prepare(&sql).map_err(be)?;
        let raws = stmt
            .query_map(params![id.as_str()], codec::row_to_rev_raw)
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;
        raws.into_iter().map(codec::build_revision).collect()
    }

    fn changes_since(
        &self,
        cursor: ChangeCursor,
    ) -> MemoryResult<(Vec<MemoryChangeEvent>, ChangeCursor)> {
        let conn = self.conn()?;
        let start = cursor.value() as i64;
        let mut stmt = conn
            .prepare("SELECT event_json FROM changes WHERE seq > ?1 ORDER BY seq")
            .map_err(be)?;
        let jsons = stmt
            .query_map(params![start], |r| r.get::<_, String>(0))
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;
        let events = jsons
            .iter()
            .map(|j| codec::unjson::<MemoryChangeEvent>(j))
            .collect::<MemoryResult<Vec<_>>>()?;
        let max_seq: i64 = conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM changes", [], |r| {
                r.get(0)
            })
            .map_err(be)?;
        Ok((events, ChangeCursor(max_seq as u64)))
    }
}

// ---- retrieval_attributions: debug provenance for retrieval results ----

/// Persisted record of a single retrieval-attribution row.
///
/// Mirrors [`dio_retrieval::attribution::RetrievalAttribution`] +
/// [`dio_retrieval::attribution::LexicalScoreEvidence`] without pulling
/// those domain types into the SQLite repo (the store crate already
/// depends on `dio_retrieval`, but keeping the persisted shape explicit
/// means the table and its decoder cannot drift from the domain model
/// by accident).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RetrievalAttributionRecord {
    /// The turn that produced this retrieval batch.
    pub turn_id: String,
    /// The matched Memory.
    pub memory_id: String,
    /// The Memory's current head revision.
    pub revision_id: String,
    /// Owning session.
    pub session: String,
    /// Owning character.
    pub character: String,
    /// Zero-based position in the deterministic result.
    pub position: u64,
    /// `|query grams ∩ document grams|`.
    pub inter: u32,
    /// `|query grams|`.
    pub q_total: u32,
    /// Content preview (first 200 chars).
    pub content_preview: String,
    /// Retrieval source ("lexical" / "semantic" / "hybrid").
    pub source: String,
    /// Whether filtered by the authority gate.
    pub was_filtered: bool,
    /// Filter reason, if `was_filtered` is true.
    pub filter_reason: Option<String>,
    /// Semantic similarity score (None for lexical-only recall).
    pub similarity: Option<f32>,
}

fn ensure_retrieval_attributions_table(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS retrieval_attributions (
            seq            INTEGER PRIMARY KEY AUTOINCREMENT,
            turn_id        TEXT    NOT NULL,
            memory_id      TEXT    NOT NULL,
            revision_id    TEXT    NOT NULL,
            session        TEXT    NOT NULL,
            character      TEXT    NOT NULL,
            position       INTEGER NOT NULL,
            inter          INTEGER NOT NULL,
            q_total        INTEGER NOT NULL,
            content_preview TEXT    NOT NULL,
            source         TEXT    NOT NULL,
            was_filtered   INTEGER NOT NULL,
            filter_reason  TEXT,
            similarity     REAL,
            UNIQUE (turn_id, memory_id)
        ) STRICT",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl SqliteCharacterMemoryRepository {
    /// Save a single retrieval-attribution row.
    ///
    /// Uses `ON CONFLICT … DO UPDATE` keyed on `(turn_id, memory_id)` so
    /// re-running the same retrieval for the same turn replaces the old row
    /// instead of accumulating duplicates.
    pub fn save_retrieval_attribution(
        &self,
        turn_id: &str,
        record: &RetrievalAttributionRecord,
    ) -> Result<(), String> {
        let conn = self.conn().map_err(|e| e.to_string())?;
        ensure_retrieval_attributions_table(&conn)?;
        conn.execute(
            "INSERT INTO retrieval_attributions (
                 turn_id, memory_id, revision_id, session, character,
                 position, inter, q_total, content_preview, source,
                 was_filtered, filter_reason, similarity
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(turn_id, memory_id) DO UPDATE SET
                 revision_id     = excluded.revision_id,
                 session         = excluded.session,
                 character       = excluded.character,
                 position        = excluded.position,
                 inter           = excluded.inter,
                 q_total         = excluded.q_total,
                 content_preview  = excluded.content_preview,
                 source          = excluded.source,
                 was_filtered    = excluded.was_filtered,
                 filter_reason   = excluded.filter_reason,
                 similarity      = excluded.similarity",
            params![
                turn_id,
                record.memory_id,
                record.revision_id,
                record.session,
                record.character,
                record.position as i64,
                record.inter as i64,
                record.q_total as i64,
                record.content_preview,
                record.source,
                i64::from(record.was_filtered),
                record.filter_reason,
                record.similarity,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// All attribution rows for one turn, ordered by position.
    pub fn get_retrieval_attributions(
        &self,
        turn_id: &str,
    ) -> Result<Vec<RetrievalAttributionRecord>, String> {
        let conn = self.conn().map_err(|e| e.to_string())?;
        ensure_retrieval_attributions_table(&conn)?;
        let mut stmt = conn
            .prepare(
                "SELECT memory_id, revision_id, session, character,
                        position, inter, q_total, content_preview, source,
                        was_filtered, filter_reason, similarity
                 FROM retrieval_attributions
                 WHERE turn_id = ?1
                 ORDER BY position",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![turn_id], |row| {
                Ok(RetrievalAttributionRecord {
                    turn_id: turn_id.to_string(),
                    memory_id: row.get(0)?,
                    revision_id: row.get(1)?,
                    session: row.get(2)?,
                    character: row.get(3)?,
                    position: row.get::<_, i64>(4)? as u64,
                    inter: row.get::<_, i64>(5)? as u32,
                    q_total: row.get::<_, i64>(6)? as u32,
                    content_preview: row.get(7)?,
                    source: row.get(8)?,
                    was_filtered: row.get::<_, i64>(9)? != 0,
                    filter_reason: row.get(10)?,
                    similarity: row.get(11)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }
}

impl ActiveMemoryHeadSource for SqliteCharacterMemoryRepository {
    /// Read every `Active` Memory and its current Head for `scope` in one query
    /// (B6c1 §4), ordered `(seq asc, memory asc)`.
    ///
    /// A **`LEFT JOIN`** (not `INNER JOIN`) is used deliberately: an `INNER JOIN`
    /// would silently drop an `Active` row whose `head` fails to resolve to a
    /// revision, hiding corruption. Instead every `Active` row is returned and a
    /// `NULL` joined revision (dangling/mismatched head) is surfaced as a typed
    /// [`MemoryError::Backend`] head-integrity error (§4.1) — behavior-equivalent
    /// to the in-memory reference, never a silent omission or a "no matches".
    fn active_memory_heads_for(
        &self,
        scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        let conn = self.conn()?;
        // This is the **only** path by which categories reach retrieval: the
        // semantic branch reads `ActiveMemoryHead.content`, never a `Revision`.
        //
        // v4 field layering is enforced right here, by which columns this
        // query names. `subject_ref` is memory layer, so it is selected and
        // travels with retrieval. The seven audit columns are version layer and
        // are deliberately **absent** — retrieval never sees a `Revision`, so
        // "audit data cannot leak into recall" is a property of this SELECT
        // rather than a rule someone has to remember.
        let sql = "SELECT m.id, m.head, m.session, m.character, \
             r.content_body, r.content_schema, r.content_categories, r.seq, r.subject_ref \
             FROM memories m \
             LEFT JOIN revisions r ON r.id = m.head AND r.memory = m.id \
             WHERE m.session = ?1 AND m.character = ?2 AND m.status = 'Active' \
             ORDER BY r.seq ASC, m.id ASC";
        let mut stmt = conn.prepare(sql).map_err(be)?;
        let rows = stmt
            .query_map(
                params![scope.session().as_str(), scope.character().as_str()],
                |row| {
                    let id: String = row.get(0)?;
                    let head: String = row.get(1)?;
                    let session: String = row.get(2)?;
                    let character: String = row.get(3)?;
                    // NULL body/seq => the LEFT JOIN found no matching head
                    // revision (dangling/mismatched head, a corruption signal).
                    let body: Option<String> = row.get(4)?;
                    let schema: Option<u32> = row.get(5)?;
                    let categories: Option<String> = row.get(6)?;
                    let seq: Option<i64> = row.get(7)?;
                    let subject: Option<String> = row.get(8)?;
                    Ok((
                        id, head, session, character, body, schema, categories, seq, subject,
                    ))
                },
            )
            .map_err(be)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(be)?;

        let mut heads = Vec::with_capacity(rows.len());
        for (id, head, session, character, body, schema, categories, seq, subject) in rows {
            // `categories` is part of the NULL check: on a dangling head every
            // joined column is NULL together, and treating a NULL anchor as
            // "no categories" would let a corrupt head slip through looking
            // like a legitimately uncategorized memory. `subject_ref` joins the
            // check for the same reason — `''` (no subject) and NULL (no head)
            // must not collapse into the same reading.
            let (Some(body), Some(schema), Some(categories), Some(seq), Some(subject)) =
                (body, schema, categories, seq, subject)
            else {
                return Err(MemoryError::Backend(format!(
                    "active memory {id} has no valid current head revision {head}"
                )));
            };
            heads.push(ActiveMemoryHead {
                memory: MemoryId::new(id),
                head: RevisionId::new(head),
                scope: codec::scope_from(&session, &character)?,
                content: MemoryContent::with_subject_ref(
                    body,
                    schema,
                    codec::categories_from_col(&categories)?,
                    codec::subject_from_col(&subject)?,
                ),
                seq: LogicalSeq(seq as u64),
            });
        }
        Ok(heads)
    }
}
