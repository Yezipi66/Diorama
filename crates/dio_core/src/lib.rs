//! Diorama core library.
//!
//! B0 established the engineering baseline: CLI dispatch + serde smoke fixture +
//! unit/integration/golden tests (see [`dispatch`], [`SmokeFixture`]).
//!
//! B1 adds the RuntimeInput Scope **skeleton types** (see [`axes`], [`scope`],
//! [`runtime_input`]): the Scope tree, the three orthogonal rendering axes, and
//! the non-compressible `current_user_input` slot. These are **types only** —
//! no Composer rendering, no U-shape ordering, no compression algorithm, no
//! Memory/Director engines, no LLM provider. Behavior is deferred to later tasks.
//!
//! B2 adds the Character Card **authoring asset schema** (see [`character_card`]):
//! the four sections (Core / Cold Start / Adaptive Interface / Extensions) plus
//! self-describing `schema_version` / `character_id`. A `CharacterCard` is an
//! authoring-time asset, distinct from the runtime [`scope::CharacterScope`]
//! projection view; B2 defines the asset schema only and does NOT implement
//! `CharacterCard -> CharacterScope` projection, cold-start include/omit, or any
//! runtime behavior.
//!
//! B3a adds the Composer **ordering pipeline** (see [`composer`]): A2 Step 3
//! (resolve the effective three-axis annotation from the static default table)
//! and Step 4 (deterministic U-shape ordering). It produces an effective
//! annotation table and an ordered [`composer::RenderNode`] list, keyed by a
//! collision-free [`composer::SortKey`]. B3a does NOT render, compress, budget,
//! truncate, emit provider input, or run Director / Memory / Perception /
//! CharacterCard projection — those are later tasks.
//!
//! B3b adds the **rendered input** step (see [`render`]): A2 Step 5 (budget
//! compression, a no-op pass-through in MVP) and Step 6 (identity render). It
//! consumes the B3a ordered [`composer::RenderNode`] list and maps it 1:1 to a
//! provider-neutral [`render::RenderedInput`] of independent
//! [`render::RenderedSegment`]s, `current_user_input` verbatim in its own
//! segment. B3b never re-flattens/reorders, does NO real compression, and emits
//! no provider adapter / prompt template / single blob — those are later tasks.
//!
//! B4 adds the **CharacterCard -> CharacterScope projection** (see [`projection`]):
//! it fills `character_core` from a deterministic field-labelled core summary and
//! decides cold start via a three-state evaluator
//! ([`projection::ColdStartDecision`]: Include / Omit / Unresolved). Cold start
//! uses **exactly one** mutually-exclusive lifecycle mode, selected by the card
//! `ExpiryPolicy` and fixed for the session; each mode reads only the facts it
//! owns, supplied via the mode-tagged [`projection::ColdStartRuntime`] (the
//! `Manual` mode carries a [`projection::ManualState`]). Included cold start is
//! carried by [`scope::ColdStartProjection`] (source + materials) and placed by
//! the Composer at slot 65 / `HeadP2` / `Low`. Projection returns a
//! [`projection::ProjectionOutput`] with typed diagnostics; it runs NO
//! Provider / Runtime / Memory engine, does NO real compression, and does NOT
//! present diagnostics.
//!
//! Debt-2 phase 4 splits the two halves of what used to be one string. A
//! [`projection::project_character_state_only`] call — the one a dialogue
//! prompt uses — leaves `character_core` empty (the card is the character's own
//! long-term model, read through `get_own_card`, not injected every turn) and
//! fills `character_state` from the [`session::SessionKernel`] instead. The card
//! and the state are separate slots at every layer, and neither is derived from
//! the other.
//!
//! B5a adds the **session / per-character turn runtime kernel** (see [`session`]):
//! the authoritative in-memory state B4 assumed but nothing produced. A
//! [`session::SessionKernel`] owns a stable internal [`session::SessionId`] and
//! editable display name, `(Session, Character)` [`session::CharacterBinding`]s,
//! each character's completed-turn count, a single-in-flight output-attempt
//! lifecycle with **atomic finalization** into an immutable metadata-only ledger
//! ([`session::AttemptRecord`]), the `Prewarm -> Active` phase, the frozen
//! per-binding [`session::LifecycleMode`] with manual retire/reactivate, honest
//! cold-start facts ([`session::ColdStartFacts`]) for B5b to derive
//! [`projection::ColdStartRuntime`] from, and the branch snapshot/provenance +
//! minimal continuous-recording contracts. B5a stores NO message/chunk text and
//! runs NO Provider / RuntimeInput assembly / projection / Composer / Memory /
//! Relationship / Custom evaluator / concurrent scheduling — those are B5b or
//! later tasks.
//!
//! B5b adds the **per-binding rendered-input glue** (see [`turn_render`]): the
//! stateless, read-only bridge from one live `(Session, Character)` binding to a
//! provider-neutral [`render::RenderedInput`]. [`turn_render::render_binding`]
//! reads the binding's honest [`session::ColdStartFacts`], maps them to
//! [`projection::ColdStartRuntime`] ([`turn_render::cold_start_runtime`]), invokes
//! [`projection::project_character`], slots the projected scope into a
//! caller-supplied [`runtime_input::RuntimeInput`] ([`turn_render::TurnInputs`]),
//! runs the existing Composer/render pipeline, and returns a
//! [`turn_render::TurnRender`] (target id + `RenderedInput` + unchanged
//! diagnostics). It is read-only toward B5a (never calls `begin_output` /
//! `complete_output`), requires the session to be `Active`, degrades cold-start
//! `Unresolved` softly (omit + diagnostic, never blocking), and authors no
//! system/user/world content. It runs NO Provider / record storage / Memory /
//! Relationship / Custom evaluation — those are later tasks.
//!
//! B6a adds the **Character Memory write & management domain** (see [`memory`]):
//! the offline, in-memory authoritative fact store B6b will persist and B6c will
//! index. It defines single-[`memory::MemoryId`] identities owned by exactly one
//! [`memory::CharacterMemoryScope`] (one internal [`session::CharacterId`] inside
//! one [`session::SessionId`] fact space, B6aR — the same character in different
//! Sessions never shares Memory), the three write-authority tiers
//! ([`memory::WriteAuthority`]), the Proposal → gate → formal-Memory lifecycle
//! (Proposal and Memory statuses are independently typed; an accepted Proposal
//! structurally carries its [`memory::MemoryId`]), non-destructive revisions with
//! immutable [`memory::RevisionId`]s, reusable effective
//! [`memory::RevisionLabel`]s, and a lightweight move-head
//! [`memory::CharacterMemoryRepository::rollback_to`]. Batch/source/visibility
//! authority is owned by the [`memory::RecorderBatchInput`]; the trusted
//! [`memory::CompletedTurnTrigger`] carries no outcome (correctness depends on the
//! upstream runner boundary); the value gate is **external** — B6a only applies a
//! supplied [`memory::GateDecision`]. Idempotency uses caller-supplied keys with
//! typed [`memory::MemoryError::IdempotencyConflict`] on divergent reuse. All
//! repository reads return owned models and it exposes NO embedding/vector method;
//! a [`memory::MemoryChangeEvent`] log keeps a future retrieval index in sync. It
//! stores NO vectors, parses NO slash commands, performs NO retrieval/injection,
//! implements NO `Scene_memory`, and runs NO production database — those are B6b,
//! B6c, or out of scope. B6aR narrows target ownership from a bare `CharacterId`
//! to a [`memory::CharacterMemoryScope`]: repository reads
//! ([`memory::CharacterMemoryRepository::memories_for`] /
//! [`memory::CharacterMemoryRepository::proposals_for`]) require the full scope,
//! every [`memory::MemoryChangeEvent`] carries the repository-derived owning
//! scope, and the trusted caller binds the target Session when constructing a
//! [`memory::NewProposal`] / [`memory::ForceWrite`]. The untrusted Recorder
//! (`RawProposal`) and knowledge-visibility stay CharacterId-based: they do not
//! choose the target Session.
//!
//! #45 adds [`paths`]: the single resolver for where the user's own files live.
//! It is the one place in this crate — and, by design, in the workspace — that
//! reads the environment to answer a filesystem question, and its doc comment
//! argues why that exception is narrower than it looks: the read is confined to
//! injected closures, so no test here consults the real process. It replaces the
//! per-call-site guesses (`HOME.unwrap_or_default()` joins, an unexpanded `~`, a
//! `.` fallback) that each meant a different answer to "where is my world", and
//! it refuses to return a relative path at all.

pub mod axes;
pub mod card_field;
pub mod card_gen;
pub mod card_revision;
pub mod card_schema;
pub mod character_card;
pub mod cluster;
pub mod composer;
pub mod divergence;
pub mod expression;
pub mod memory;
pub mod paths;
pub mod placeholder;
pub mod portrait;
pub mod projection;
pub mod render;
pub mod runtime_input;
pub mod scope;
pub mod self_check;
pub mod session;
pub mod transcript;
pub mod turn_render;
pub mod window;

pub use axes::{Annotated, Compressibility, Compressible, Priority};
pub use card_field::{
    card_content_hash, card_field_value, declares_mutable, diff_cards, expiry_policy_text,
    is_identity_field, is_relationship_field, is_user_editable_identity_field, parse_expiry_policy,
    set_card_field_value, validate_machine_value, CardFieldDiff, ClaimSource, FieldChangeClaim,
    FieldWriteError, ValueRejected, CARD_FIELD_PATHS, LIST_FIELD_PATHS, LLM_WRITABLE_FIELDS,
    MACHINE_MAX_LIST_ELEMENTS, MACHINE_MAX_VALUE_CHARS,
};
pub use card_gen::{manifest, FieldManifest, Importance};
pub use card_revision::{
    apply_claim, compare_versions, current_card, ensure_baseline, head_of, history_of,
    plan_rollback, warnings_for, AppliedClaim, ApplyRefusal, ApplyWarning, CardComparison,
    CardRevision, CardRevisionStore, HistoryError,
};
pub use card_schema::{
    migrate_card, migrate_card_json, migrate_history, CardMigration, CardMigrationStep,
    CardSchemaError, CURRENT_SCHEMA_NUMBER, OLDEST_SUPPORTED_SCHEMA_NUMBER,
};
pub use character_card::CharacterCard;
pub use composer::{ComposeError, RenderNode};
pub use divergence::{
    divergence_of, DivergenceConfig, DivergenceCounter, DivergenceField, DivergenceStore,
    DivergenceTrigger, FieldDivergence, DEFAULT_DIVERGENCE_THRESHOLD, DIVERGENCE_FIELDS,
};
pub use memory::{
    validate_authority_combo, BatchIdempotencyKey, ChangeCursor, CharacterMemoryRepository,
    CharacterMemoryScope, CompletedTurnTrigger, ForceWrite, ForceWriteIdempotencyKey,
    ForceWriteResult, GateDecision, GateOutcome, InMemoryCharacterMemoryRepository,
    KnowledgeVisibility, LogicalSeq, MemoryChangeEvent, MemoryContent, MemoryError, MemoryId,
    MemoryIdSource, MemoryNotification, MemoryOrigin, MemoryProposalId, MemoryRecord, MemoryResult,
    MemoryStatus, NewProposal, NewRevision, ProposalRecord, ProposalStatus, RawProposal,
    RecipientAuthority, RecorderBatchId, RecorderBatchInput, RecorderResult, RejectionReason,
    Revision, RevisionId, RevisionLabel, SequentialMemoryIds, SourceRef, WriteAuthority,
};
pub use placeholder::{
    reference, CastNames, NameSource, NoNames, Placeholder, PlaceholderError, UNNAMED_DISPLAY,
};
pub use portrait::{PortraitError, PortraitProvider, PortraitRequest};
pub use projection::{
    core_summary, project_character, project_character_state_only, project_character_with_depth,
    ColdStartDecision, ColdStartRuntime, DiagnosticSubject, ManualState, OmitReason,
    ProjectionDiagnostic, ProjectionOutput, UnresolvedReason,
};
pub use render::{RenderedInput, RenderedSegment};
pub use runtime_input::RuntimeInput;
pub use scope::{
    CharacterState, ColdStartMaterial, ColdStartProjection, ColdStartSource, ConversationTurn,
    CurrentUserInput, DirectedRelationship, EvolvedField, StateField, StateFieldKind,
    StateReadPolicy, TurnSpeaker, DIRECTED_BY_OWNER,
};
pub use self_check::{pre_speech_self_check, PRE_SPEECH_SELF_CHECK_LABEL};
pub use session::{
    AttemptRecord, BranchProvenance, CardInstance, ChapterNodeId, CharacterBinding, CharacterId,
    CharacterIdError, ColdStartFacts, ContinuousRecordingState, EvolvedInterior, FailureReason,
    IdSource, InstanceTag, InvalidBranchReason, LifecycleMode, ManualOpError, ManualRuntime,
    OutputAttemptId, OutputOutcome, OutputState, SequentialIds, SessionError, SessionId,
    SessionKernel, SessionPhase, SessionResult, SessionSnapshot,
};
pub use transcript::{
    InMemoryTranscript, NewTurn, ToolCallMeta, TranscriptError, TranscriptResult, TranscriptStore,
    TurnError, TurnId, TurnRecord,
};
pub use turn_render::{cold_start_runtime, render_binding, B5bError, TurnInputs, TurnRender};
pub use window::{older_turns_for_summary, windowed_history, ConversationWindow, WindowedHistory};

use std::fmt;

use serde::{Deserialize, Serialize};

/// Crate version, sourced from Cargo metadata.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Minimal, business-neutral smoke fixture used to prove serde JSON parsing.
/// This is NOT a domain type — it is a throwaway shape for B0 verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmokeFixture {
    pub name: String,
    pub value: i64,
    pub tags: Vec<String>,
}

/// Parse a `SmokeFixture` from a JSON string.
///
/// Returns a `serde_json::Error` on malformed input; callers are expected to
/// surface a clear message (see `dispatch`).
pub fn parse_smoke(input: &str) -> Result<SmokeFixture, serde_json::Error> {
    serde_json::from_str(input)
}

/// Human-friendly greeting used by the `hello` command.
pub fn greeting() -> String {
    format!("Hello from Diorama core v{VERSION}")
}

/// CLI help text.
pub fn help_text() -> String {
    format!(
        "diorama {VERSION}

USAGE:
  diorama <COMMAND> [ARGS]

COMMANDS:
  hello               Print a greeting
  parse <JSON>        Parse a minimal smoke JSON fixture and echo it

OPTIONS:
  -h, --help          Show this help
  -V, --version       Show version
"
    )
}

/// Errors surfaced by the CLI dispatcher.
///
/// Marked `#[non_exhaustive]` so future variants (e.g. an I/O error once the
/// CLI touches the filesystem) can be added without breaking downstream
/// `match` arms across crate boundaries.
#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CliError {
    UnknownCommand(String),
    MissingArgument(String),
    Parse(String),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::UnknownCommand(cmd) => {
                write!(f, "unknown command: '{cmd}' (try --help)")
            }
            CliError::MissingArgument(what) => {
                write!(f, "missing argument: {what}")
            }
            CliError::Parse(msg) => write!(f, "invalid JSON: {msg}"),
        }
    }
}

impl std::error::Error for CliError {}

/// Pure, testable CLI dispatch. Takes already-collected args (without the
/// binary name) and returns the text to print on success.
///
/// Keeping dispatch pure (returning a `String` instead of printing) is what
/// lets us unit-test the CLI without spawning a process.
pub fn dispatch(args: &[String]) -> Result<String, CliError> {
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") | Some("help") => Ok(help_text()),
        Some("-V") | Some("--version") | Some("version") => Ok(format!("diorama {VERSION}")),
        Some("hello") => Ok(greeting()),
        Some("parse") => {
            let json = args
                .get(1)
                .ok_or_else(|| CliError::MissingArgument("parse <JSON>".to_string()))?;
            parse_smoke(json)
                .map(|fixture| format!("{fixture:?}"))
                .map_err(|err| CliError::Parse(err.to_string()))
        }
        Some(other) => Err(CliError::UnknownCommand(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn version_is_non_empty() {
        assert!(!VERSION.is_empty());
    }

    #[test]
    fn dispatch_no_args_shows_help() {
        let out = dispatch(&[]).expect("help should succeed");
        assert!(out.contains("USAGE"));
    }

    #[test]
    fn dispatch_hello() {
        let out = dispatch(&args(&["hello"])).expect("hello should succeed");
        assert!(out.contains("Hello from Diorama"));
    }

    #[test]
    fn dispatch_version() {
        let out = dispatch(&args(&["--version"])).expect("version should succeed");
        assert!(out.contains("diorama"));
    }

    #[test]
    fn dispatch_unknown_command_errors() {
        let err = dispatch(&args(&["frobnicate"])).unwrap_err();
        assert_eq!(err, CliError::UnknownCommand("frobnicate".to_string()));
    }

    #[test]
    fn parse_valid_fixture() {
        let json = r#"{"name":"x","value":7,"tags":["a"]}"#;
        let parsed = parse_smoke(json).expect("valid JSON should parse");
        assert_eq!(
            parsed,
            SmokeFixture {
                name: "x".to_string(),
                value: 7,
                tags: vec!["a".to_string()],
            }
        );
    }

    #[test]
    fn parse_malformed_json_errors() {
        let err = parse_smoke("{ not json }").unwrap_err();
        // A clear, non-panicking error must be produced.
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn dispatch_parse_surfaces_clear_error_on_bad_json() {
        let err = dispatch(&args(&["parse", "{ oops"])).unwrap_err();
        match err {
            CliError::Parse(msg) => assert!(!msg.is_empty()),
            other => panic!("expected Parse error, got {other:?}"),
        }
    }
}
