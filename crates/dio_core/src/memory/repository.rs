//! The authoritative Character Memory repository contract and a deterministic
//! in-memory implementation (§13).
//!
//! **Authoritative fact store only.** No vectors, embeddings, keyword indices,
//! similarity search, or index rebuild live here — those belong to the separate
//! future B6c retrieval boundary. All read methods return **owned** records/read
//! models (CR-1) so a future B6b SQLite implementation needs no internal object
//! cache to satisfy lifetimes.
//!
//! Explicit atomic transitions replace unrestricted setters: proposals move only
//! via [`CharacterMemoryRepository::promote_proposal`] /
//! [`CharacterMemoryRepository::reject_proposal`] (routed by
//! [`CharacterMemoryRepository::apply_gate_decision`], M2), and memories only via
//! `deprecate_/soft_delete_/reactivate_memory`.

use std::collections::BTreeMap;

use super::authority::{RecipientAuthority, WriteAuthority};
use super::batch::RecorderBatchInput;
use super::change::{ChangeCursor, MemoryChangeEvent};
use super::error::{MemoryError, MemoryResult};
use super::extraction::{bind_proposal, ExtractionPass, ExtractionReceipt, TurnSeq};
use super::head_source::{ActiveMemoryHead, ActiveMemoryHeadSource};
use super::ids::{
    BatchIdempotencyKey, ForceWriteIdempotencyKey, MemoryId, MemoryIdSource, MemoryProposalId,
    RecorderBatchId, RevisionId, SequentialMemoryIds,
};
use super::notification::{ForceWriteResult, MemoryNotification, PromoteResult};
use super::proposal::{
    GateDecision, GateOutcome, NewProposal, ProposalRecord, ProposalStatus, RejectionReason,
};
use super::record::{MemoryOrigin, MemoryRecord, MemoryStatus};
use super::revision::{LogicalSeq, NewRevision, Revision, RevisionLabel};
use super::scope::CharacterMemoryScope;
use super::write::ForceWrite;

/// The authoritative Character Memory fact store (§13).
///
/// All reads return owned snapshots (CR-1). Idempotency is enforced by direct
/// key/identity lookup only (DP3) — never by scanning content or similarity.
pub trait CharacterMemoryRepository {
    /// Record a Recorder batch, returning its id.
    ///
    /// Idempotent on [`RecorderBatchInput::idempotency_key`]: an identical
    /// request replays the existing id; a reuse with a different request is an
    /// [`MemoryError::IdempotencyConflict`] (M1).
    fn record_batch(&mut self, input: RecorderBatchInput) -> MemoryResult<RecorderBatchId>;

    /// Insert a Proposal into an existing batch after G2 validation.
    fn insert_proposal(&mut self, proposal: NewProposal) -> MemoryResult<MemoryProposalId>;

    /// How far extraction has run in `scope`; `None` = it never has.
    ///
    /// See [`super::extraction`] for why one number that says what is **done**
    /// replaces a list of what is owed.
    fn extraction_watermark(&self, scope: &CharacterMemoryScope) -> MemoryResult<Option<TurnSeq>>;

    /// Commit one extraction pass: its batch, its proposals, and the watermark
    /// they justify — **together or not at all**.
    ///
    /// ⚠ This is one method rather than `record_batch` + `insert_proposal` +
    /// some `set_watermark` precisely because no ordering of those three is
    /// crash-safe: leave the watermark behind and the next run files every
    /// memory a second time; put it in front and the memories are lost with
    /// nothing to show that they are missing. [`super::extraction`] works
    /// through why there is no third option.
    ///
    /// Semantics:
    ///
    /// - **Stale pass.** If the stored watermark is already at or beyond
    ///   [`ExtractionPass::through`], nothing is written and the receipt comes
    ///   back with [`ExtractionReceipt::stale`] set and the *existing*
    ///   watermark. Not an error: a process that committed and then died before
    ///   it could say so will offer the same pass again, and doing nothing is
    ///   the right answer.
    /// - **Empty proposals.** A valid pass. "Nothing in these turns was worth
    ///   recording" advances the watermark, or those turns are re-read for ever.
    /// - **Every proposal is bound to [`ExtractionPass::scope`].** A
    ///   [`super::batch::RawProposal`] naming a different `proposed_owner` is
    ///   [`MemoryError::UnauthorizedOwner`] — the extractor is a hint producer
    ///   and may not widen ownership (G2).
    /// - **G2 in full.** Each proposal must cite at least one source, cite only
    ///   sources in the batch, be storable, and have an owner the batch's
    ///   visibility authorizes for every cite.
    /// - **Rollback.** Any failure leaves the store exactly as it was,
    ///   including the watermark.
    fn record_extraction(&mut self, pass: ExtractionPass) -> MemoryResult<ExtractionReceipt>;

    /// All Proposals owned by `scope` (owned snapshots; full-scope isolation).
    ///
    /// The same character in a different Session is never returned; there is no
    /// cross-Session fallback (B6aR).
    fn proposals_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<ProposalRecord>>;

    /// Apply an **externally supplied** gate decision (M2): validate identity,
    /// persist the decision, then atomically promote or reject.
    fn apply_gate_decision(
        &mut self,
        id: &MemoryProposalId,
        decision: GateDecision,
    ) -> MemoryResult<GateOutcome>;

    /// Atomically promote a `PendingGate` Proposal to a formal Memory (G1).
    ///
    /// Idempotent on `MemoryProposalId`: re-promoting an already-accepted
    /// Proposal replays the original [`PromoteResult`].
    fn promote_proposal(&mut self, id: &MemoryProposalId) -> MemoryResult<PromoteResult>;

    /// Reject a `PendingGate` Proposal (audit record retained; idempotent).
    fn reject_proposal(
        &mut self,
        id: &MemoryProposalId,
        reason: RejectionReason,
    ) -> MemoryResult<()>;

    /// Execute a force write, bypassing the ordinary value gate (§9).
    ///
    /// Idempotent on `ForceWriteIdempotencyKey`: an identical request replays the
    /// original [`ForceWriteResult`]; a reuse with a different request is an
    /// [`MemoryError::IdempotencyConflict`] (M1).
    fn force_write(
        &mut self,
        write: ForceWrite,
        key: ForceWriteIdempotencyKey,
    ) -> MemoryResult<ForceWriteResult>;

    /// Append a new revision to the Memory's current head (§8).
    fn add_revision(&mut self, id: &MemoryId, revision: NewRevision) -> MemoryResult<RevisionId>;

    /// Move the effective head to an earlier revision in the current lineage,
    /// superseding newer effective revisions (immutable id preserved, CR-3).
    fn rollback_to(&mut self, id: &MemoryId, to: &RevisionId) -> MemoryResult<()>;

    /// Transition an `Active` Memory to `Deprecated`.
    fn deprecate_memory(&mut self, id: &MemoryId) -> MemoryResult<()>;

    /// Transition an admitted Memory to `SoftDeleted`.
    fn soft_delete_memory(&mut self, id: &MemoryId) -> MemoryResult<()>;

    /// Transition a `SoftDeleted` Memory back to `Active`.
    fn reactivate_memory(&mut self, id: &MemoryId) -> MemoryResult<()>;

    /// The owned read model of one Memory.
    fn memory(&self, id: &MemoryId) -> MemoryResult<MemoryRecord>;

    /// All Memories owned by `scope` (owned snapshots; full-scope isolation).
    ///
    /// The same character in a different Session is never returned, and a new
    /// Session scope inherits nothing; there is no cross-Session fallback (B6aR).
    fn memories_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<MemoryRecord>>;

    /// The whole effective lineage (labeled revisions, head last; owned).
    fn effective_revisions(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>>;

    /// The full revision history incl. superseded revisions, in creation order.
    fn revision_history(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>>;

    /// Drain the retrieval-sync change log from `cursor`, with the next cursor.
    fn changes_since(
        &self,
        cursor: ChangeCursor,
    ) -> MemoryResult<(Vec<MemoryChangeEvent>, ChangeCursor)>;
}

/// A stored batch: its id plus the authoritative input (for idempotency, M1).
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredBatch {
    id: RecorderBatchId,
    input: RecorderBatchInput,
}

/// A stored force write: the original request plus its result (for replay, M1).
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredForceWrite {
    request: ForceWrite,
    result: ForceWriteResult,
}

/// A deterministic, in-memory [`CharacterMemoryRepository`] for pure domain
/// tests (no DB, no wall-clock; logical sequence only).
#[derive(Debug, Clone, Default)]
pub struct InMemoryCharacterMemoryRepository {
    ids: SequentialMemoryIds,
    batches: BTreeMap<RecorderBatchId, StoredBatch>,
    batch_keys: BTreeMap<BatchIdempotencyKey, RecorderBatchId>,
    proposals: BTreeMap<MemoryProposalId, ProposalRecord>,
    memories: BTreeMap<MemoryId, MemoryRecord>,
    revisions: BTreeMap<MemoryId, Vec<Revision>>,
    force_keys: BTreeMap<ForceWriteIdempotencyKey, StoredForceWrite>,
    archive_counts: BTreeMap<(MemoryId, u32), u32>,
    changes: Vec<MemoryChangeEvent>,
    watermarks: BTreeMap<CharacterMemoryScope, TurnSeq>,
    seq: u64,
}

impl InMemoryCharacterMemoryRepository {
    /// A fresh, empty repository with an unprefixed id source.
    pub fn new() -> Self {
        Self::default()
    }

    /// A fresh repository whose ids carry a prefix (keeps id spaces distinct in
    /// a deterministic multi-repository test).
    pub fn with_prefix(prefix: impl Into<String>) -> Self {
        Self {
            ids: SequentialMemoryIds::with_prefix(prefix),
            ..Self::default()
        }
    }

    /// The next logical sequence stamp.
    fn next_seq(&mut self) -> LogicalSeq {
        self.seq += 1;
        LogicalSeq(self.seq)
    }

    /// The effective label of a Memory's current head (genesis if not found).
    fn head_label(&self, id: &MemoryId, head: &RevisionId) -> RevisionLabel {
        let Some(revs) = self.revisions.get(id) else {
            return RevisionLabel::GENESIS;
        };
        for rev in revs {
            if &rev.id == head {
                return rev.effective_label.unwrap_or(RevisionLabel::GENESIS);
            }
        }
        RevisionLabel::GENESIS
    }
}

impl CharacterMemoryRepository for InMemoryCharacterMemoryRepository {
    fn record_batch(&mut self, input: RecorderBatchInput) -> MemoryResult<RecorderBatchId> {
        if let Some(existing) = self.batch_keys.get(&input.idempotency_key) {
            let existing = existing.clone();
            let Some(stored) = self.batches.get(&existing) else {
                return Err(MemoryError::UnknownBatch { batch: existing });
            };
            if stored.input == input {
                return Ok(existing);
            }
            return Err(MemoryError::IdempotencyConflict);
        }
        let id = self.ids.next_batch();
        self.batch_keys
            .insert(input.idempotency_key.clone(), id.clone());
        self.batches.insert(
            id.clone(),
            StoredBatch {
                id: id.clone(),
                input,
            },
        );
        Ok(id)
    }

    fn insert_proposal(&mut self, proposal: NewProposal) -> MemoryResult<MemoryProposalId> {
        let Some(batch) = self.batches.get(&proposal.batch) else {
            return Err(MemoryError::UnknownBatch {
                batch: proposal.batch.clone(),
            });
        };
        if proposal.cites.is_empty() {
            return Err(MemoryError::UnknownSource);
        }
        if !proposal.content.is_storable() {
            return Err(MemoryError::Unstorable);
        }
        for cite in &proposal.cites {
            if !batch.input.sources.contains(cite) {
                return Err(MemoryError::UnknownSource);
            }
            // Knowledge visibility authorizes the CHARACTER (R2); it does not
            // determine the target Session, which the trusted caller bound into
            // `proposal.scope`.
            if !batch.input.is_authorized(cite, &proposal.scope.character) {
                return Err(MemoryError::UnauthorizedOwner {
                    owner: proposal.scope.character.clone(),
                });
            }
        }
        let id = self.ids.next_proposal();
        let record = ProposalRecord {
            id: id.clone(),
            batch: proposal.batch,
            scope: proposal.scope,
            content: proposal.content,
            cites: proposal.cites,
            status: ProposalStatus::PendingGate,
            provenance: proposal.provenance,
        };
        self.proposals.insert(id.clone(), record);
        Ok(id)
    }

    fn extraction_watermark(&self, scope: &CharacterMemoryScope) -> MemoryResult<Option<TurnSeq>> {
        Ok(self.watermarks.get(scope).copied())
    }

    fn record_extraction(&mut self, pass: ExtractionPass) -> MemoryResult<ExtractionReceipt> {
        let ExtractionPass {
            scope,
            through,
            batch: batch_input,
            proposals: raws,
        } = pass;
        let existing = self.watermarks.get(&scope).copied();
        if let Some(mark) = existing.filter(|mark| *mark >= through) {
            return Ok(ExtractionReceipt {
                batch: None,
                proposals: Vec::new(),
                watermark: mark,
                stale: true,
            });
        }
        // ⭐ All-or-nothing without a transaction log: stage the whole pass on
        // a copy and publish it only once every step has succeeded. The partial
        // state is not rolled back — it is never reachable, which is the same
        // guarantee `TransactionBehavior::Immediate` gives the persistent
        // implementation, and the reason the two can be held to parity.
        let mut staged = self.clone();
        let batch = staged.record_batch(batch_input)?;
        let mut proposals = Vec::with_capacity(raws.len());
        for raw in raws {
            let bound = bind_proposal(&scope, batch.clone(), raw)?;
            proposals.push(staged.insert_proposal(bound)?);
        }
        staged.watermarks.insert(scope, through);
        *self = staged;
        Ok(ExtractionReceipt {
            batch: Some(batch),
            proposals,
            watermark: through,
            stale: false,
        })
    }

    fn proposals_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<ProposalRecord>> {
        Ok(self
            .proposals
            .values()
            .filter(|p| &p.scope == scope)
            .cloned()
            .collect())
    }

    fn apply_gate_decision(
        &mut self,
        id: &MemoryProposalId,
        decision: GateDecision,
    ) -> MemoryResult<GateOutcome> {
        match decision {
            GateDecision::Accepted => {
                let result = self.promote_proposal(id)?;
                Ok(GateOutcome::Promoted(result))
            }
            GateDecision::Rejected(reason) => {
                self.reject_proposal(id, reason)?;
                Ok(GateOutcome::Rejected(reason))
            }
        }
    }

    fn promote_proposal(&mut self, id: &MemoryProposalId) -> MemoryResult<PromoteResult> {
        let Some(proposal) = self.proposals.get(id) else {
            return Err(MemoryError::UnknownProposal {
                proposal: id.clone(),
            });
        };
        match &proposal.status {
            ProposalStatus::Accepted { memory } => {
                let memory = memory.clone();
                let scope = proposal.scope.clone();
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
        let scope = proposal.scope.clone();
        let content = proposal.content.clone();
        let sources = proposal.cites.clone();
        // Provenance was recorded at intake, when the source turn was still at
        // hand; promotion carries it rather than reconstructing it.
        let provenance = proposal.provenance.clone();

        let memory_id = self.ids.next_memory();
        let rev_id = self.ids.next_revision();
        let seq = self.next_seq();

        let genesis = Revision {
            id: rev_id.clone(),
            effective_label: Some(RevisionLabel::GENESIS),
            archive_label: None,
            memory: memory_id.clone(),
            parent: None,
            content,
            seq,
            authority: WriteAuthority::Lazy,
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
        self.memories.insert(memory_id.clone(), record);
        self.revisions.insert(memory_id.clone(), vec![genesis]);
        if let Some(stored) = self.proposals.get_mut(id) {
            stored.status = ProposalStatus::Accepted {
                memory: memory_id.clone(),
            };
        }
        // Event scope is derived from the authoritative record scope (B6aR/DP-B).
        self.changes.push(MemoryChangeEvent::Created {
            memory: memory_id.clone(),
            scope: scope.clone(),
            head: rev_id,
        });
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
        let Some(proposal) = self.proposals.get_mut(id) else {
            return Err(MemoryError::UnknownProposal {
                proposal: id.clone(),
            });
        };
        match &proposal.status {
            ProposalStatus::Accepted { .. } => Err(MemoryError::InvalidStatusTransition),
            ProposalStatus::Rejected(_) => Ok(()),
            ProposalStatus::PendingGate => {
                proposal.status = ProposalStatus::Rejected(reason);
                Ok(())
            }
        }
    }

    fn force_write(
        &mut self,
        write: ForceWrite,
        key: ForceWriteIdempotencyKey,
    ) -> MemoryResult<ForceWriteResult> {
        if let Some(stored) = self.force_keys.get(&key) {
            if stored.request == write {
                return Ok(stored.result.clone());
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
        let memory_id = self.ids.next_memory();
        let rev_id = self.ids.next_revision();
        let seq = self.next_seq();

        let genesis = Revision {
            id: rev_id.clone(),
            effective_label: Some(RevisionLabel::GENESIS),
            archive_label: None,
            memory: memory_id.clone(),
            parent: None,
            content: write.content.clone(),
            seq,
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
        self.memories.insert(memory_id.clone(), record);
        self.revisions.insert(memory_id.clone(), vec![genesis]);
        // Event scope is derived from the authoritative record scope (B6aR/DP-B).
        self.changes.push(MemoryChangeEvent::Created {
            memory: memory_id.clone(),
            scope: write.scope.clone(),
            head: rev_id,
        });
        let result = ForceWriteResult {
            memory: memory_id.clone(),
            notifications: vec![MemoryNotification::Written {
                memory: memory_id,
                scope: write.scope.clone(),
                source: write.write_authority,
            }],
        };
        self.force_keys.insert(
            key,
            StoredForceWrite {
                request: write,
                result: result.clone(),
            },
        );
        Ok(result)
    }

    fn add_revision(&mut self, id: &MemoryId, revision: NewRevision) -> MemoryResult<RevisionId> {
        let (head_id, scope) = {
            let Some(memory) = self.memories.get(id) else {
                return Err(MemoryError::UnknownMemory { memory: id.clone() });
            };
            if memory.status != MemoryStatus::Active {
                return Err(MemoryError::InvalidStatusTransition);
            }
            (memory.head.clone(), memory.scope.clone())
        };
        if !revision.content.is_storable() {
            return Err(MemoryError::Unstorable);
        }
        let new_label = self.head_label(id, &head_id).next();
        let new_id = self.ids.next_revision();
        let seq = self.next_seq();
        let new_rev = Revision {
            id: new_id.clone(),
            effective_label: Some(new_label),
            archive_label: None,
            memory: id.clone(),
            parent: Some(head_id),
            content: revision.content,
            seq,
            authority: revision.authority,
            provenance: revision.provenance,
        };
        self.revisions.entry(id.clone()).or_default().push(new_rev);
        if let Some(memory) = self.memories.get_mut(id) {
            memory.head = new_id.clone();
        }
        self.changes.push(MemoryChangeEvent::RevisionAdded {
            memory: id.clone(),
            scope,
            revision: new_id.clone(),
        });
        Ok(new_id)
    }

    fn rollback_to(&mut self, id: &MemoryId, to: &RevisionId) -> MemoryResult<()> {
        let (old_head, scope) = {
            let Some(memory) = self.memories.get(id) else {
                return Err(MemoryError::UnknownMemory { memory: id.clone() });
            };
            if memory.status != MemoryStatus::Active {
                return Err(MemoryError::InvalidStatusTransition);
            }
            (memory.head.clone(), memory.scope.clone())
        };
        let Some(revs) = self.revisions.get(id) else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        let mut target_label: Option<u32> = None;
        for rev in revs {
            if &rev.id == to {
                target_label = rev.effective_label.map(|l| l.value());
            }
        }
        let Some(target_num) = target_label else {
            return Err(MemoryError::InvalidRollbackTarget { target: to.clone() });
        };
        let mut supersede: Vec<(usize, u32)> = Vec::new();
        if let Some(revs) = self.revisions.get(id) {
            for (idx, rev) in revs.iter().enumerate() {
                if let Some(label) = rev.effective_label {
                    if label.value() > target_num {
                        supersede.push((idx, label.value()));
                    }
                }
            }
        }
        for (idx, label_num) in supersede {
            let key = (id.clone(), label_num);
            let counter = self.archive_counts.entry(key).or_insert(0);
            *counter += 1;
            let n = *counter;
            if let Some(revs) = self.revisions.get_mut(id) {
                let rev = &mut revs[idx];
                rev.effective_label = None;
                rev.archive_label = Some(format!("invalid_{n}_rev{label_num}"));
            }
        }
        if &old_head == to {
            return Ok(());
        }
        if let Some(memory) = self.memories.get_mut(id) {
            memory.head = to.clone();
        }
        self.changes
            .push(MemoryChangeEvent::EffectiveRevisionChanged {
                memory: id.clone(),
                scope,
                current_revision: to.clone(),
            });
        Ok(())
    }

    fn deprecate_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let scope = {
            let Some(memory) = self.memories.get_mut(id) else {
                return Err(MemoryError::UnknownMemory { memory: id.clone() });
            };
            if memory.status != MemoryStatus::Active {
                return Err(MemoryError::InvalidStatusTransition);
            }
            memory.status = MemoryStatus::Deprecated;
            memory.scope.clone()
        };
        self.changes.push(MemoryChangeEvent::Deprecated {
            memory: id.clone(),
            scope,
        });
        Ok(())
    }

    fn soft_delete_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let scope = {
            let Some(memory) = self.memories.get_mut(id) else {
                return Err(MemoryError::UnknownMemory { memory: id.clone() });
            };
            if !matches!(
                memory.status,
                MemoryStatus::Active | MemoryStatus::Deprecated
            ) {
                return Err(MemoryError::InvalidStatusTransition);
            }
            memory.status = MemoryStatus::SoftDeleted;
            memory.scope.clone()
        };
        self.changes.push(MemoryChangeEvent::SoftDeleted {
            memory: id.clone(),
            scope,
        });
        Ok(())
    }

    fn reactivate_memory(&mut self, id: &MemoryId) -> MemoryResult<()> {
        let scope = {
            let Some(memory) = self.memories.get_mut(id) else {
                return Err(MemoryError::UnknownMemory { memory: id.clone() });
            };
            if memory.status != MemoryStatus::SoftDeleted {
                return Err(MemoryError::InvalidStatusTransition);
            }
            memory.status = MemoryStatus::Active;
            memory.scope.clone()
        };
        self.changes.push(MemoryChangeEvent::Reactivated {
            memory: id.clone(),
            scope,
        });
        Ok(())
    }

    fn memory(&self, id: &MemoryId) -> MemoryResult<MemoryRecord> {
        let Some(memory) = self.memories.get(id) else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        Ok(memory.clone())
    }

    fn memories_for(&self, scope: &CharacterMemoryScope) -> MemoryResult<Vec<MemoryRecord>> {
        Ok(self
            .memories
            .values()
            .filter(|m| &m.scope == scope)
            .cloned()
            .collect())
    }

    fn effective_revisions(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>> {
        let Some(revs) = self.revisions.get(id) else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        let mut out: Vec<Revision> = revs.iter().filter(|r| r.is_effective()).cloned().collect();
        out.sort_by_key(|r| r.effective_label.map(|l| l.value()).unwrap_or(0));
        Ok(out)
    }

    fn revision_history(&self, id: &MemoryId) -> MemoryResult<Vec<Revision>> {
        let Some(revs) = self.revisions.get(id) else {
            return Err(MemoryError::UnknownMemory { memory: id.clone() });
        };
        let mut out = revs.clone();
        out.sort_by_key(|r| r.seq.0);
        Ok(out)
    }

    fn changes_since(
        &self,
        cursor: ChangeCursor,
    ) -> MemoryResult<(Vec<MemoryChangeEvent>, ChangeCursor)> {
        let start = (cursor.value() as usize).min(self.changes.len());
        let events = self.changes[start..].to_vec();
        Ok((events, ChangeCursor(self.changes.len() as u64)))
    }
}

impl ActiveMemoryHeadSource for InMemoryCharacterMemoryRepository {
    /// Read every `Active` Memory and its current Head for `scope` (B6c1 §4).
    ///
    /// Filters by `status == Active` and the exact scope, resolves each memory's
    /// `head` against its revision list, and returns the complete set ordered by
    /// `(seq asc, memory asc)`. A memory whose `head` does not resolve to a
    /// stored revision is a head-integrity violation and yields a typed
    /// [`MemoryError::Backend`] — never a silent omission (§4.1).
    fn active_memory_heads_for(
        &self,
        scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        let mut heads: Vec<ActiveMemoryHead> = Vec::new();
        for (id, record) in &self.memories {
            if record.status != MemoryStatus::Active || &record.scope != scope {
                continue;
            }
            let head_rev = self
                .revisions
                .get(id)
                .and_then(|revs| revs.iter().find(|r| r.id == record.head))
                .ok_or_else(|| {
                    MemoryError::Backend(format!(
                        "active memory {} has no valid current head revision {}",
                        id.as_str(),
                        record.head.as_str()
                    ))
                })?;
            heads.push(ActiveMemoryHead {
                memory: id.clone(),
                head: record.head.clone(),
                scope: record.scope.clone(),
                content: head_rev.content.clone(),
                seq: head_rev.seq,
            });
        }
        heads.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.memory.cmp(&b.memory)));
        Ok(heads)
    }
}

/// Validate that a persisted `(WriteAuthority, RecipientAuthority)` pair is
/// internally consistent for the path that produced it (Fix 3).
///
/// Legal pairs:
///
/// - `(Lazy, UpstreamKnowledgeVisibility)` — the ordinary automatic path;
/// - `(ExplicitIntentConfirmed | SlashCommand, ExplicitUserForceWrite)` — a
///   user force write.
///
/// `Lazy` on the force-write path is a [`MemoryError::NonForceWriteAuthority`];
/// any other contradiction is an [`MemoryError::InvalidAuthorityCombination`].
pub fn validate_authority_combo(
    write: WriteAuthority,
    recipient: RecipientAuthority,
) -> MemoryResult<()> {
    match (write, recipient) {
        (WriteAuthority::Lazy, RecipientAuthority::UpstreamKnowledgeVisibility) => Ok(()),
        (w, RecipientAuthority::ExplicitUserForceWrite) if w.is_force_write() => Ok(()),
        (WriteAuthority::Lazy, RecipientAuthority::ExplicitUserForceWrite) => {
            Err(MemoryError::NonForceWriteAuthority)
        }
        _ => Err(MemoryError::InvalidAuthorityCombination),
    }
}
