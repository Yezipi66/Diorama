//! Column/JSON encoding between domain models and SQLite rows.
//!
//! Scalar enums and identities map to structured columns (D6); nested
//! collections (`Vec<SourceRef>`) and complete idempotency replay evidence are
//! stored as canonical `serde_json`. Bodies are stored **verbatim** (never
//! parsed, scored, or sanitized).

use std::collections::{BTreeMap, BTreeSet};

use dio_core::memory::{
    BatchIdempotencyKey, Categories, CharacterMemoryScope, ForceWriteIdempotencyKey, GameTime,
    MemoryChangeEvent, MemoryContent, MemoryId, MemoryOrigin, MemoryProposalId, MemoryRecord,
    MemoryResult, MemoryStatus, ProposalRecord, ProposalStatus, RecipientAuthority,
    RecorderBatchInput, RejectionReason, Revision, RevisionId, RevisionLabel, RevisionProvenance,
    SourceRef, SourceType, SubjectRef, WriteAuthority, WriteMode,
};
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TurnId;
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

// ---- subject + provenance <-> columns ----

/// The subject column plus the audit columns, as they sit on a
/// `revisions`/`proposals` row.
///
/// Grouped into one struct so the read path, the write path, and the column
/// lists cannot drift apart one field at a time. ⭐ That grouping is what made
/// the v5 `source_turn` column a three-line change instead of a hunt through
/// hand-written tuples — the same reason `promote_proposal`'s bespoke SELECT
/// was folded into this decoder.
pub(super) struct AuditCols {
    pub subject_ref: String,
    pub source_excerpt: String,
    pub source_type: String,
    pub write_mode: String,
    pub write_reason: String,
    pub created_at: String,
    pub vocab_version: i64,
    pub prompt_version: i64,
    pub source_turn: String,
}

impl AuditCols {
    /// Read the columns by name from a row.
    pub(super) fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(AuditCols {
            subject_ref: row.get("subject_ref")?,
            source_excerpt: row.get("source_excerpt")?,
            source_type: row.get("source_type")?,
            write_mode: row.get("write_mode")?,
            write_reason: row.get("write_reason")?,
            created_at: row.get("created_at")?,
            vocab_version: row.get("vocab_version")?,
            prompt_version: row.get("prompt_version")?,
            source_turn: row.get("source_turn")?,
        })
    }
}

/// Decode the memory-layer `subject_ref` column (`''` = no subject).
///
/// A stored value that no longer satisfies the domain invariants is a **decode
/// error**, not a silent `None` — the same rule categories follow, and for the
/// same reason: absence is a meaningful value here, so quietly manufacturing it
/// out of corruption would forge a deliberate decision.
pub(super) fn subject_from_col(raw: &str) -> MemoryResult<Option<SubjectRef>> {
    SubjectRef::from_storage(raw).map_err(|e| be(format!("invalid subject_ref column: {e}")))
}

/// Decode the version-layer audit columns.
pub(super) fn provenance_from_cols(cols: &AuditCols) -> MemoryResult<RevisionProvenance> {
    let source_type = SourceType::from_token(&cols.source_type)
        .ok_or_else(|| be(format!("unknown source_type column: {}", cols.source_type)))?;
    let write_mode = WriteMode::from_token(&cols.write_mode)
        .ok_or_else(|| be(format!("unknown write_mode column: {}", cols.write_mode)))?;
    let created_at = GameTime::from_storage(&cols.created_at)
        .map_err(|e| be(format!("invalid created_at column: {e}")))?;
    Ok(RevisionProvenance {
        source_excerpt: opt_text(&cols.source_excerpt),
        source_type,
        write_mode,
        write_reason: opt_text(&cols.write_reason),
        created_at,
        // `0` is the "not recorded" sentinel; a real version is >= 1.
        vocab_version: opt_version(cols.vocab_version),
        prompt_version: opt_version(cols.prompt_version),
        // `''` means the writer had no recorded turn to point at — which is
        // every row written before v5, and every write that happened outside a
        // conversation.
        source_turn: opt_text(&cols.source_turn).map(TurnId::new),
    })
}

/// `""` in a free-text audit column means "not recorded".
///
/// `Some("")` is not a value worth distinguishing from `None` here: an excerpt
/// or a reason of zero length records nothing either way.
fn opt_text(raw: &str) -> Option<String> {
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

fn opt_version(raw: i64) -> Option<u32> {
    if raw <= 0 {
        None
    } else {
        Some(raw as u32)
    }
}

/// Encode an optional free-text audit value for its column.
pub(super) fn text_to_col(value: Option<&String>) -> String {
    value.cloned().unwrap_or_default()
}

/// Encode an optional turn link (`None` -> `''`, "no turn recorded").
pub(super) fn turn_to_col(value: Option<&TurnId>) -> String {
    value.map(|id| id.as_str().to_string()).unwrap_or_default()
}

/// Encode an optional version counter (`None` -> the `0` sentinel).
pub(super) fn version_to_col(value: Option<u32>) -> i64 {
    value.map(|v| v as i64).unwrap_or(0)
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

/// Rebuild a scope from two raw SQLite columns.
///
/// A stored `character` that does not meet the [`CharacterId`] spec is a
/// corrupt row — written before the spec existed, or edited by hand — and it
/// is reported, never accepted and never fatal. Accepting it would be worse
/// than failing: two spellings of one character silently become two scopes,
/// and half of someone's memory disappears from every query. Panicking would
/// also be worse: a single bad row would take down a read of every other row
/// with it.
///
/// [`MemoryError::Backend`](dio_core::memory::MemoryError::Backend) exists for
/// exactly this — a storage layer honestly surfacing a failure through the
/// shared `MemoryResult` contract instead of aborting.
pub(super) fn scope_from(session: &str, character: &str) -> MemoryResult<CharacterMemoryScope> {
    let character = CharacterId::try_new(character)
        .map_err(|e| be(format!("corrupt `character` column: {e}")))?;
    Ok(CharacterMemoryScope::new(
        SessionId::new(session),
        character,
    ))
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
        scope: scope_from(&raw.session, &raw.character)?,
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
    pub audit: AuditCols,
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
        audit: AuditCols::from_row(row)?,
    })
}

pub(super) fn build_proposal(raw: ProbRaw) -> MemoryResult<ProposalRecord> {
    use dio_core::memory::RecorderBatchId;
    let cites: Vec<SourceRef> = unjson(&raw.cites_json)?;
    Ok(ProposalRecord {
        id: MemoryProposalId::new(raw.id),
        batch: RecorderBatchId::new(raw.batch),
        scope: scope_from(&raw.session, &raw.character)?,
        content: MemoryContent::with_subject_ref(
            raw.body,
            raw.schema as u32,
            categories_from_col(&raw.categories)?,
            subject_from_col(&raw.audit.subject_ref)?,
        ),
        cites,
        status: proposal_status_from_cols(&raw.status_kind, raw.status_memory, raw.status_reason)?,
        provenance: provenance_from_cols(&raw.audit)?,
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
    pub audit: AuditCols,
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
        audit: AuditCols::from_row(row)?,
    })
}

pub(super) fn build_revision(raw: RevRaw) -> MemoryResult<Revision> {
    use dio_core::memory::LogicalSeq;
    Ok(Revision {
        id: RevisionId::new(raw.id),
        effective_label: raw.effective_label.map(|v| RevisionLabel(v as u32)),
        archive_label: raw.archive_label,
        memory: MemoryId::new(raw.memory),
        parent: raw.parent.map(RevisionId::new),
        content: MemoryContent::with_subject_ref(
            raw.body,
            raw.schema as u32,
            categories_from_col(&raw.categories)?,
            subject_from_col(&raw.audit.subject_ref)?,
        ),
        seq: LogicalSeq(raw.seq as u64),
        authority: write_authority_from_str(&raw.authority)?,
        provenance: provenance_from_cols(&raw.audit)?,
    })
}
