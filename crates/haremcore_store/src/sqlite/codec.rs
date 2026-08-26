//! Column/JSON encoding between domain models and SQLite rows.
//!
//! Scalar enums and identities map to structured columns (D6); nested
//! collections (`Vec<SourceRef>`) and complete idempotency replay evidence are
//! stored as canonical `serde_json`. Bodies are stored **verbatim** (never
//! parsed, scored, or sanitized).

use std::collections::{BTreeMap, BTreeSet};

use haremcore_core::memory::{
    BatchIdempotencyKey, Categories, CharacterMemoryScope, ForceWriteIdempotencyKey,
    MemoryChangeEvent, MemoryContent, MemoryId, MemoryOrigin, MemoryProposalId, MemoryRecord,
    MemoryResult, MemoryStatus, ProposalRecord, ProposalStatus, RecipientAuthority,
    RecorderBatchInput, RejectionReason, Revision, RevisionId, RevisionLabel, SourceRef,
    WriteAuthority,
};
use haremcore_core::session::{CharacterId, SessionId};
use rusqlite::Row;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::be;

// ---- RecorderBatchInput persistence DTO ----
//
// `RecorderBatchInput.visibility` is a `BTreeMap<SourceRef, _>`; `serde_json`
// rejects struct-keyed maps, so we persist a canonical, order-stable pair list.
// Structurally equal inputs produce byte-identical JSON (BTree iteration is
// sorted), which is the authoritative idempotency replay evidence (D6/M1).

#[derive(Serialize, Deserialize)]
struct BatchInputDto {
    idempotency_key: String,
    sources: Vec<SourceRef>,
    visibility: Vec<(SourceRef, Vec<CharacterId>)>,
}

pub(super) fn batch_input_to_json(input: &RecorderBatchInput) -> MemoryResult<String> {
    let dto = BatchInputDto {
        idempotency_key: input.idempotency_key.as_str().to_string(),
        sources: input.sources.iter().cloned().collect(),
        visibility: input
            .visibility
            .iter()
            .map(|(source, who)| (source.clone(), who.iter().cloned().collect()))
            .collect(),
    };
    json(&dto)
}

pub(super) fn batch_input_from_json(text: &str) -> MemoryResult<RecorderBatchInput> {
    let dto: BatchInputDto = unjson(text)?;
    let sources: BTreeSet<SourceRef> = dto.sources.into_iter().collect();
    let visibility: BTreeMap<SourceRef, BTreeSet<CharacterId>> = dto
        .visibility
        .into_iter()
        .map(|(source, who)| (source, who.into_iter().collect()))
        .collect();
    Ok(RecorderBatchInput::new(
        BatchIdempotencyKey::new(dto.idempotency_key),
        sources,
        visibility,
    ))
}

// ---- JSON helpers (deterministic: BTreeSet/BTreeMap serialize in sorted order) ----

pub(super) fn json<T: Serialize>(value: &T) -> MemoryResult<String> {
    serde_json::to_string(value).map_err(be)
}

pub(super) fn unjson<T: DeserializeOwned>(text: &str) -> MemoryResult<T> {
    serde_json::from_str(text).map_err(be)
}

// ---- Category anchors <-> `content_categories` column ----

/// Decode the space-delimited `content_categories` column.
///
/// A stored value that no longer satisfies the domain invariants is a **decode
/// error**, not a silent empty set: emptiness is a meaningful value here ("the
/// writer was unsure"), so quietly substituting it for corruption would forge a
/// deliberate decision out of a broken row.
///
/// Legacy rows hold `''` (the column default) and decode to no categories — the
/// truthful answer for content written before categories existed.
pub(super) fn categories_from_col(raw: &str) -> MemoryResult<Categories> {
    Categories::from_storage(raw).map_err(|e| be(format!("invalid content_categories column: {e}")))
}

// ---- Scalar enum <-> column text (all core enums are #[non_exhaustive]) ----

pub(super) fn write_authority_to_str(a: WriteAuthority) -> MemoryResult<&'static str> {
    match a {
        WriteAuthority::Lazy => Ok("Lazy"),
        WriteAuthority::ExplicitIntentConfirmed => Ok("ExplicitIntentConfirmed"),
        WriteAuthority::SlashCommand => Ok("SlashCommand"),
        _ => Err(be("unhandled WriteAuthority variant")),
    }
}

pub(super) fn write_authority_from_str(s: &str) -> MemoryResult<WriteAuthority> {
    match s {
        "Lazy" => Ok(WriteAuthority::Lazy),
        "ExplicitIntentConfirmed" => Ok(WriteAuthority::ExplicitIntentConfirmed),
        "SlashCommand" => Ok(WriteAuthority::SlashCommand),
        other => Err(be(format!("unknown WriteAuthority column: {other}"))),
    }
}

pub(super) fn recipient_authority_to_str(a: RecipientAuthority) -> MemoryResult<&'static str> {
    match a {
        RecipientAuthority::UpstreamKnowledgeVisibility => Ok("UpstreamKnowledgeVisibility"),
        RecipientAuthority::ExplicitUserForceWrite => Ok("ExplicitUserForceWrite"),
        _ => Err(be("unhandled RecipientAuthority variant")),
    }
}

pub(super) fn recipient_authority_from_str(s: &str) -> MemoryResult<RecipientAuthority> {
    match s {
        "UpstreamKnowledgeVisibility" => Ok(RecipientAuthority::UpstreamKnowledgeVisibility),
        "ExplicitUserForceWrite" => Ok(RecipientAuthority::ExplicitUserForceWrite),
        other => Err(be(format!("unknown RecipientAuthority column: {other}"))),
    }
}

pub(super) fn memory_status_to_str(s: MemoryStatus) -> MemoryResult<&'static str> {
    match s {
        MemoryStatus::Active => Ok("Active"),
        MemoryStatus::Deprecated => Ok("Deprecated"),
        MemoryStatus::SoftDeleted => Ok("SoftDeleted"),
        _ => Err(be("unhandled MemoryStatus variant")),
    }
}

pub(super) fn memory_status_from_str(s: &str) -> MemoryResult<MemoryStatus> {
    match s {
        "Active" => Ok(MemoryStatus::Active),
        "Deprecated" => Ok(MemoryStatus::Deprecated),
        "SoftDeleted" => Ok(MemoryStatus::SoftDeleted),
        other => Err(be(format!("unknown MemoryStatus column: {other}"))),
    }
}

pub(super) fn rejection_reason_to_str(r: RejectionReason) -> MemoryResult<&'static str> {
    match r {
        RejectionReason::UnauthorizedOwner => Ok("UnauthorizedOwner"),
        RejectionReason::UnknownSource => Ok("UnknownSource"),
        RejectionReason::LowValue => Ok("LowValue"),
        RejectionReason::UnknownCharacter => Ok("UnknownCharacter"),
        RejectionReason::Unstorable => Ok("Unstorable"),
        _ => Err(be("unhandled RejectionReason variant")),
    }
}

pub(super) fn rejection_reason_from_str(s: &str) -> MemoryResult<RejectionReason> {
    match s {
        "UnauthorizedOwner" => Ok(RejectionReason::UnauthorizedOwner),
        "UnknownSource" => Ok(RejectionReason::UnknownSource),
        "LowValue" => Ok(RejectionReason::LowValue),
        "UnknownCharacter" => Ok(RejectionReason::UnknownCharacter),
        "Unstorable" => Ok(RejectionReason::Unstorable),
        other => Err(be(format!("unknown RejectionReason column: {other}"))),
    }
}

// ---- Composite (payload-carrying, exhaustive) enums -> columns ----

/// `(kind, ref)` columns for a memory origin.
pub(super) fn origin_cols(origin: &MemoryOrigin) -> (&'static str, String) {
    match origin {
        MemoryOrigin::Promoted(p) => ("Promoted", p.as_str().to_string()),
        MemoryOrigin::ForceWrite(k) => ("ForceWrite", k.as_str().to_string()),
    }
}

pub(super) fn origin_from_cols(kind: &str, reference: &str) -> MemoryResult<MemoryOrigin> {
    match kind {
        "Promoted" => Ok(MemoryOrigin::Promoted(MemoryProposalId::new(reference))),
        "ForceWrite" => Ok(MemoryOrigin::ForceWrite(ForceWriteIdempotencyKey::new(
            reference,
        ))),
        other => Err(be(format!("unknown MemoryOrigin kind column: {other}"))),
    }
}

/// `(kind, memory, reason)` columns for a proposal status.
#[allow(dead_code)]
pub(super) fn proposal_status_cols(
    status: &ProposalStatus,
) -> MemoryResult<(&'static str, Option<String>, Option<String>)> {
    match status {
        ProposalStatus::PendingGate => Ok(("PendingGate", None, None)),
        ProposalStatus::Accepted { memory } => {
            Ok(("Accepted", Some(memory.as_str().to_string()), None))
        }
        ProposalStatus::Rejected(reason) => Ok((
            "Rejected",
            None,
            Some(rejection_reason_to_str(*reason)?.to_string()),
        )),
    }
}

pub(super) fn proposal_status_from_cols(
    kind: &str,
    memory: Option<String>,
    reason: Option<String>,
) -> MemoryResult<ProposalStatus> {
    match kind {
        "PendingGate" => Ok(ProposalStatus::PendingGate),
        "Accepted" => {
            let memory = memory.ok_or_else(|| be("Accepted proposal missing memory column"))?;
            Ok(ProposalStatus::Accepted {
                memory: MemoryId::new(memory),
            })
        }
        "Rejected" => {
            let reason = reason.ok_or_else(|| be("Rejected proposal missing reason column"))?;
            Ok(ProposalStatus::Rejected(rejection_reason_from_str(
                &reason,
            )?))
        }
        other => Err(be(format!("unknown ProposalStatus kind column: {other}"))),
    }
}

/// The `(session, character)` columns of a change event's repository-derived
/// scope (DP-B). Every current variant carries a scope.
pub(super) fn event_scope_cols(event: &MemoryChangeEvent) -> MemoryResult<(String, String)> {
    let scope = match event {
        MemoryChangeEvent::Created { scope, .. }
        | MemoryChangeEvent::RevisionAdded { scope, .. }
        | MemoryChangeEvent::EffectiveRevisionChanged { scope, .. }
        | MemoryChangeEvent::Deprecated { scope, .. }
        | MemoryChangeEvent::SoftDeleted { scope, .. }
        | MemoryChangeEvent::Reactivated { scope, .. } => scope,
        _ => return Err(be("change event missing scope")),
    };
    Ok((
        scope.session().as_str().to_string(),
        scope.character().as_str().to_string(),
    ))
}

pub(super) fn scope_from(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character))
}

// ---- Raw row projections (only rusqlite::get; safe inside query_map) ----

pub(super) struct MemRaw {
    pub id: String,
    pub session: String,
    pub character: String,
    pub status: String,
    pub head: String,
    pub write_authority: String,
    pub recipient_authority: String,
    pub origin_kind: String,
    pub origin_ref: String,
    pub sources_json: String,
}

pub(super) fn row_to_mem_raw(row: &Row) -> rusqlite::Result<MemRaw> {
    Ok(MemRaw {
        id: row.get("id")?,
        session: row.get("session")?,
        character: row.get("character")?,
        status: row.get("status")?,
        head: row.get("head")?,
        write_authority: row.get("write_authority")?,
        recipient_authority: row.get("recipient_authority")?,
        origin_kind: row.get("origin_kind")?,
        origin_ref: row.get("origin_ref")?,
        sources_json: row.get("sources_json")?,
    })
}

pub(super) fn build_memory(raw: MemRaw) -> MemoryResult<MemoryRecord> {
    let sources: Vec<SourceRef> = unjson(&raw.sources_json)?;
    Ok(MemoryRecord {
        id: MemoryId::new(raw.id),
        scope: scope_from(&raw.session, &raw.character),
        status: memory_status_from_str(&raw.status)?,
        head: RevisionId::new(raw.head),
        write_authority: write_authority_from_str(&raw.write_authority)?,
        recipient_authority: recipient_authority_from_str(&raw.recipient_authority)?,
        origin: origin_from_cols(&raw.origin_kind, &raw.origin_ref)?,
        sources,
    })
}

pub(super) struct ProbRaw {
    pub id: String,
    pub batch: String,
    pub session: String,
    pub character: String,
    pub body: String,
    pub schema: i64,
    pub categories: String,
    pub cites_json: String,
    pub status_kind: String,
    pub status_memory: Option<String>,
    pub status_reason: Option<String>,
}

pub(super) fn row_to_prob_raw(row: &Row) -> rusqlite::Result<ProbRaw> {
    Ok(ProbRaw {
        id: row.get("id")?,
        batch: row.get("batch")?,
        session: row.get("session")?,
        character: row.get("character")?,
        body: row.get("content_body")?,
        schema: row.get("content_schema")?,
        categories: row.get("content_categories")?,
        cites_json: row.get("cites_json")?,
        status_kind: row.get("status_kind")?,
        status_memory: row.get("status_memory")?,
        status_reason: row.get("status_reason")?,
    })
}

pub(super) fn build_proposal(raw: ProbRaw) -> MemoryResult<ProposalRecord> {
    use haremcore_core::memory::RecorderBatchId;
    let cites: Vec<SourceRef> = unjson(&raw.cites_json)?;
    Ok(ProposalRecord {
        id: MemoryProposalId::new(raw.id),
        batch: RecorderBatchId::new(raw.batch),
        scope: scope_from(&raw.session, &raw.character),
        content: MemoryContent::with_categories(
            raw.body,
            raw.schema as u32,
            categories_from_col(&raw.categories)?,
        ),
        cites,
        status: proposal_status_from_cols(&raw.status_kind, raw.status_memory, raw.status_reason)?,
    })
}

pub(super) struct RevRaw {
    pub id: String,
    pub memory: String,
    pub effective_label: Option<i64>,
    pub archive_label: Option<String>,
    pub parent: Option<String>,
    pub body: String,
    pub schema: i64,
    pub categories: String,
    pub seq: i64,
    pub authority: String,
}

pub(super) fn row_to_rev_raw(row: &Row) -> rusqlite::Result<RevRaw> {
    Ok(RevRaw {
        id: row.get("id")?,
        memory: row.get("memory")?,
        effective_label: row.get("effective_label")?,
        archive_label: row.get("archive_label")?,
        parent: row.get("parent")?,
        body: row.get("content_body")?,
        schema: row.get("content_schema")?,
        categories: row.get("content_categories")?,
        seq: row.get("seq")?,
        authority: row.get("authority")?,
    })
}

pub(super) fn build_revision(raw: RevRaw) -> MemoryResult<Revision> {
    use haremcore_core::memory::LogicalSeq;
    Ok(Revision {
        id: RevisionId::new(raw.id),
        effective_label: raw.effective_label.map(|v| RevisionLabel(v as u32)),
        archive_label: raw.archive_label,
        memory: MemoryId::new(raw.memory),
        parent: raw.parent.map(RevisionId::new),
        content: MemoryContent::with_categories(
            raw.body,
            raw.schema as u32,
            categories_from_col(&raw.categories)?,
        ),
        seq: LogicalSeq(raw.seq as u64),
        authority: write_authority_from_str(&raw.authority)?,
    })
}
