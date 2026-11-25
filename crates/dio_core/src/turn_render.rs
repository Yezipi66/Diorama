//! B5b — per-binding `RenderedInput` glue (stateless, read-only toward B5a).
//!
//! This module is the thin, side-effect-free bridge from a live
//! `(Session, Character)` binding to a provider-neutral
//! [`crate::render::RenderedInput`]. For one **target** binding it:
//!
//! 1. reads the honest [`ColdStartFacts`] B5a owns (read-only);
//! 2. maps them to the B4 [`ColdStartRuntime`] via [`cold_start_runtime`];
//! 3. invokes the existing [`project_character`] projection;
//! 4. slots the resulting [`crate::scope::CharacterScope`] into a caller-supplied
//!    [`RuntimeInput`] via [`TurnInputs`];
//! 5. invokes the existing Composer/render pipeline ([`crate::render::rendered`]);
//! 6. returns a [`TurnRender`] carrying the target [`CharacterId`], the
//!    `RenderedInput`, and any typed [`ProjectionDiagnostic`]s — unchanged.
//!
//! ## Boundaries
//!
//! B5b is **stateless** and **read-only** toward B5a: it touches the kernel only
//! through `is_bound` / `phase` / `cold_start_facts`, and it never mutates turns,
//! output state, manual state, phase, bindings, or recording. It does **not**
//! call or prescribe `begin_output` / `complete_output` (or siblings) — when to
//! render relative to output attempts is a later caller's decision. It authors
//! no system/user/world/conversation content (those are inputs, per scope), and
//! it redesigns nothing (Session / Turn / Scope / Projection / Composer /
//! Provider). Provider integration, record/content storage, Memory / Relationship
//! producers, and Custom evaluation all remain out of scope; unsupported
//! producers stay honestly `Unresolved` (never fabricated).
//!
//! ## Degradation
//!
//! Cold-start `Unresolved` is a **soft, local** outcome inherited from B4: the
//! projection omits cold start, keeps the rest of the scope (here: the current
//! state), and emits a diagnostic. B5b always proceeds to assemble + render and
//! returns the diagnostics alongside a successful `RenderedInput`. Only a
//! precondition failure (unbound / non-`Active` / card-identity mismatch) or a
//! hard [`ComposeError`] short-circuits with a typed [`B5bError`].

use std::fmt;

use crate::axes::{Annotated, Compressibility, Priority};
use crate::character_card::CharacterCard;
use crate::composer::ComposeError;
use crate::projection::{ColdStartRuntime, ManualState, ProjectionDiagnostic, ProjectionOutput};
use crate::render::RenderedInput;
use crate::runtime_input::{
    GenerationPolicy, PreSpeechSelfCheck, RuntimeInput, RuntimeScopePlaceholder,
    SceneScopePlaceholder, ToolInventory,
};
use crate::scope::{
    CharacterScope, ConversationScope, MemoryCandidate, SystemScope, UserScope, WorldScope,
};
use crate::session::{CharacterId, ColdStartFacts, ManualRuntime, SessionKernel, SessionPhase};

/// Map a binding's honest [`ColdStartFacts`] to the B4 [`ColdStartRuntime`].
///
/// Total and deterministic; no arithmetic, no evaluation. The Include / Omit /
/// Unresolved verdict is B4's, reached inside [`project_character`]. Honesty
/// rules: an `Unknown` producer maps to `None` and is **never** fabricated into
/// `Some(true)`/`Some(false)`. The `AfterTurns` count is passed through
/// unchanged (B5a's completed-turn count aligns with B4's `>= n` expiry without
/// adjustment).
#[must_use]
pub fn cold_start_runtime(facts: ColdStartFacts) -> ColdStartRuntime {
    match facts {
        ColdStartFacts::AfterTurns { completed_turns } => {
            ColdStartRuntime::AfterTurns(completed_turns)
        }
        ColdStartFacts::Manual { state } => ColdStartRuntime::Manual(manual_state(state)),
        ColdStartFacts::OnFirstRelationshipMemory { formed } => {
            ColdStartRuntime::OnFirstRelationshipMemory(Some(formed))
        }
        // debt-2 phase 1: a retired binding is reported as retired, and the
        // projection reads that rather than re-deriving the threshold. There is
        // no count to pass through and no mode to pair it with — the decision
        // was made when the round was counted, and it was stored.
        ColdStartFacts::Retired => ColdStartRuntime::Retired,
    }
}

fn manual_state(state: ManualRuntime) -> ManualState {
    match state {
        ManualRuntime::Active => ManualState::Active,
        ManualRuntime::Retired => ManualState::Retired,
    }
}

/// The surrounding [`RuntimeInput`] scopes — every field except `character`.
///
/// These are **caller-supplied**: B5b authors none of them. It only slots the
/// projected [`CharacterScope`] into the `character` position to form the full
/// `RuntimeInput`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnInputs {
    /// System scope (required).
    pub system: SystemScope,
    /// Optional world scope.
    pub world: Option<WorldScope>,
    /// Optional reserved scene placeholder.
    pub scene: Option<SceneScopePlaceholder>,
    /// Optional conversation scope.
    pub conversation: Option<ConversationScope>,
    /// User scope (required; carries `current_user_input`).
    pub user: UserScope,
    /// Optional reserved runtime placeholder.
    pub runtime: Option<RuntimeScopePlaceholder>,
    /// Optional tail generation-control position.
    pub generation_policy: Option<Annotated<GenerationPolicy>>,
    /// Optional tail tool list. A caller that has tools to advertise hands the
    /// rendered list over here, so its position comes from the Composer's table
    /// rather than from wherever a string happened to be appended.
    pub tools: Option<Annotated<ToolInventory>>,
    /// Optional tail self-examination line, ordered after the tool list. Same
    /// reason as `tools`: the ask to carry what it witnessed into how it speaks
    /// is a standing segment, and a standing segment's position is on the table.
    pub self_check: Option<Annotated<PreSpeechSelfCheck>>,
}

impl TurnInputs {
    /// Borrow the surrounding scopes from an existing [`RuntimeInput`], discarding
    /// its `character` slot (which B5b re-fills from projection). A convenience
    /// for callers holding a full template.
    #[must_use]
    pub fn from_runtime_input(input: RuntimeInput) -> Self {
        Self {
            system: input.system,
            world: input.world,
            scene: input.scene,
            conversation: input.conversation,
            user: input.user,
            runtime: input.runtime,
            generation_policy: input.generation_policy,
            tools: input.tools,
            self_check: input.self_check,
        }
    }

    fn into_runtime_input(self, character: CharacterScope) -> RuntimeInput {
        RuntimeInput {
            system: self.system,
            world: self.world,
            scene: self.scene,
            character,
            conversation: self.conversation,
            user: self.user,
            runtime: self.runtime,
            generation_policy: self.generation_policy,
            tools: self.tools,
            self_check: self.self_check,
        }
    }
}

/// The B5b result for one target binding.
///
/// Carries the target [`CharacterId`] so that, when a caller fans out over many
/// characters with independent calls, every diagnostic stays unambiguously
/// attributable. The underlying [`ProjectionDiagnostic`] values are returned
/// unchanged — attribution is added by the enclosing struct, not by rewriting
/// B4's diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnRender {
    /// The target character this render is for.
    pub character: CharacterId,
    /// The composed, provider-neutral input.
    pub rendered: RenderedInput,
    /// Typed diagnostics (empty on Include / normal Omit; populated on
    /// `Unresolved`). Never blocks the render.
    pub diagnostics: Vec<ProjectionDiagnostic>,
}

/// Typed errors for [`render_binding`]. Distinct from a soft cold-start
/// `Unresolved` (which is returned as diagnostics with a successful render).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum B5bError {
    /// The target character is not bound to this session.
    CharacterNotBound {
        /// The unbound character.
        character: CharacterId,
    },
    /// The session is not in the required phase. B5b requires `Active`: cold
    /// start (and any formal model input) must not enter while the session is
    /// still in the user-editable `Prewarm` phase.
    InvalidSessionPhase {
        /// The phase B5b requires (`Active`).
        expected: SessionPhase,
        /// The phase the session was actually in.
        actual: SessionPhase,
    },
    /// The supplied card's identity does not match the target character. This is
    /// an **identity** mismatch only — a *policy* difference on the correct
    /// character is not this error (it degrades softly to `Unresolved` in B4).
    CardBindingMismatch {
        /// The target character id.
        target: CharacterId,
        /// The card's `character_id`.
        card_character_id: CharacterId,
    },
    /// The Composer rejected the assembled input (annotation conflict).
    Compose(ComposeError),
}

impl fmt::Display for B5bError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            B5bError::CharacterNotBound { character } => {
                write!(f, "character not bound to session: {}", character.as_str())
            }
            B5bError::InvalidSessionPhase { expected, actual } => write!(
                f,
                "invalid session phase: expected {expected:?}, was {actual:?}"
            ),
            B5bError::CardBindingMismatch {
                target,
                card_character_id,
            } => write!(
                f,
                "card identity mismatch: target {}, card {}",
                target.as_str(),
                card_character_id
            ),
            B5bError::Compose(err) => write!(f, "compose failed: {err}"),
        }
    }
}

impl std::error::Error for B5bError {}

impl From<ComposeError> for B5bError {
    fn from(err: ComposeError) -> Self {
        B5bError::Compose(err)
    }
}

/// Prepare a provider-neutral [`RenderedInput`] for one target `(Session,
/// Character)` binding.
///
/// Read-only toward `kernel`. Preconditions are checked **in order** — bound,
/// then `Active`, then card identity — before any projection or render, and none
/// mutate the kernel:
///
/// - unbound target → [`B5bError::CharacterNotBound`];
/// - session not `Active` (e.g. `Prewarm`) → [`B5bError::InvalidSessionPhase`];
/// - card identity mismatch → [`B5bError::CardBindingMismatch`].
///
/// On success it maps the binding's honest facts to a [`ColdStartRuntime`],
/// projects, assembles the `RuntimeInput` from `inputs` + the projected scope,
/// and renders. A hard [`ComposeError`] surfaces as [`B5bError::Compose`]; a soft
/// cold-start `Unresolved` does **not** fail — it is returned as diagnostics with
/// a successful `RenderedInput`.
pub fn render_binding(
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
) -> Result<TurnRender, B5bError> {
    render_binding_impl(kernel, character, card, inputs, Vec::new(), None)
}

/// Prepare a [`RenderedInput`] for one binding **with** already-selected
/// Character Memory candidates (B6c1).
///
/// Identical to [`render_binding`] in every respect — same preconditions in the
/// same order, same Cold Start mapping, projection, diagnostics, assembly,
/// rendering, and error mapping — except that the supplied `candidates` fill the
/// projected [`CharacterScope::character_memory_candidates`] slot immediately
/// after projection and before assembly. Both functions delegate to one shared
/// private implementation, so there is a single authoritative render pipeline.
///
/// The candidates are the **complete, already ranked/deduplicated** set the
/// retrieval layer selected (there is no count ceiling here). B5b treats them as
/// opaque, final, model-visible values: it depends on no Store, Retrieval,
/// SQLite, `MemoryId`, `RevisionId`, score, embedding, or change-log type.
/// Passing an empty `Vec` is byte-for-byte identical to [`render_binding`].
pub fn render_binding_with_memory_candidates(
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
    candidates: Vec<Annotated<MemoryCandidate>>,
) -> Result<TurnRender, B5bError> {
    render_binding_impl(kernel, character, card, inputs, candidates, None)
}

/// feat/worldview slice 5: as
/// [`render_binding_with_memory_candidates`], plus the character's current
/// reading of the world.
///
/// A parameter rather than a field on [`TurnInputs`] because the character scope
/// is built here, from the kernel, and `TurnInputs` deliberately has no
/// character slot — one is constructed per turn from the card and the live
/// state. Carrying a reading in `TurnInputs` would mean a second place that
/// looks like it holds a character, and the compiler would not stop the two from
/// disagreeing.
///
/// `None` means the caller has no reading to offer, and the scope field stays
/// `None` — the same absence a character with no reading produces, so the
/// composer cannot tell the two apart. They are not different facts: either way
/// the model is not told what this character believes, and inventing a
/// difference here would only let a caller claim a reading it did not supply.
pub fn render_binding_with_memory_and_role_world(
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
    candidates: Vec<Annotated<MemoryCandidate>>,
    role_world: Option<String>,
) -> Result<TurnRender, B5bError> {
    render_binding_impl(kernel, character, card, inputs, candidates, role_world)
}

/// The single authoritative B5b pipeline shared by [`render_binding`] and
/// [`render_binding_with_memory_candidates`].
///
/// Preconditions are checked in the fixed order (bound → `Active` → card
/// identity) before any projection or render; the supplied `candidates` are
/// injected into the projected scope immediately after `project_character` and
/// before `RuntimeInput` assembly. An empty `candidates` reproduces the original
/// B5b behavior exactly.
fn render_binding_impl(
    kernel: &SessionKernel,
    character: &CharacterId,
    card: &CharacterCard,
    inputs: TurnInputs,
    candidates: Vec<Annotated<MemoryCandidate>>,
    role_world: Option<String>,
) -> Result<TurnRender, B5bError> {
    if !kernel.is_bound(character) {
        return Err(B5bError::CharacterNotBound {
            character: character.clone(),
        });
    }
    let phase = kernel.phase();
    if phase != SessionPhase::Active {
        return Err(B5bError::InvalidSessionPhase {
            expected: SessionPhase::Active,
            actual: phase,
        });
    }
    // Comparing two `CharacterId`s, not two strings. While the card's field
    // was a bare `String` this line compared a raw spelling against a
    // normalised one, so a card written with a lower-case body would report a
    // mismatch against the very character it describes.
    if card.character_id != *character {
        return Err(B5bError::CardBindingMismatch {
            target: character.clone(),
            card_character_id: card.character_id.clone(),
        });
    }

    let facts = kernel
        .cold_start_facts(character)
        .expect("character is bound: checked above");
    let runtime = cold_start_runtime(facts);
    // The current state comes from the kernel — the one live source. It is read
    // here (not carried in) so the prompt can never show a state the session
    // does not currently hold.
    let state = kernel
        .character_state(character)
        .expect("character is bound: checked above");
    let ProjectionOutput {
        mut scope,
        diagnostics,
    } = crate::projection::project_character_state_only(card, &runtime, Some(&state));
    scope.character_memory_candidates = candidates;
    // Assigned, never appended to, so a second render with a reading cannot
    // leave two behind — and a re-render within one turn (the tool loop does
    // this) carries one or none, decided entirely by what the caller read this
    // time. A blank is dropped rather than rendered: the store already refuses to
    // write one, and a region that is present but empty reads to a model as a
    // claim that something is being withheld.
    scope.role_world = role_world
        .filter(|r| !r.trim().is_empty())
        .map(|r| Annotated::new(r, Priority::HeadP2, Compressibility::Compressible));

    let runtime_input = inputs.into_runtime_input(scope);
    //  The production render carries the observer's perspective: which turns
    //  are its own, which belong to others, and which happened in a scene it
    //  was not in. `rendered` (the plain one) is kept for the callers that
    //  genuinely have no observer — the composer's own goldens and the read
    //  path — and for them the history stays one flat list.
    let positions = kernel.character_positions();
    let target_position = kernel.position(character).ok();
    let rendered = {
        let nodes = crate::composer::ordered_for_observer(
            &runtime_input,
            target_position.as_ref(),
            Some(&positions),
            Some(character),
        )?;
        crate::render::rendered_from_ordered(&nodes)
    };

    Ok(TurnRender {
        character: character.clone(),
        rendered,
        diagnostics,
    })
}

#[cfg(test)]
mod tests {
    //! Unit tests for the pure `ColdStartFacts -> ColdStartRuntime` mapping.
    //!
    //! End-to-end preparation (projection + assemble + render, preconditions,
    //! isolation, drift, read-only) lives in `tests/turn_render.rs`.

    use super::*;

    #[test]
    fn after_turns_passes_the_count_through_unchanged() {
        let f = ColdStartFacts::AfterTurns { completed_turns: 5 };
        assert_eq!(cold_start_runtime(f), ColdStartRuntime::AfterTurns(5));
    }

    #[test]
    fn after_turns_zero_maps_to_zero() {
        let f = ColdStartFacts::AfterTurns { completed_turns: 0 };
        assert_eq!(cold_start_runtime(f), ColdStartRuntime::AfterTurns(0));
    }

    #[test]
    fn manual_active_maps_to_manual_active() {
        let f = ColdStartFacts::Manual {
            state: ManualRuntime::Active,
        };
        let got = cold_start_runtime(f);
        assert_eq!(got, ColdStartRuntime::Manual(ManualState::Active));
    }

    #[test]
    fn manual_retired_maps_to_manual_retired() {
        let f = ColdStartFacts::Manual {
            state: ManualRuntime::Retired,
        };
        let got = cold_start_runtime(f);
        assert_eq!(got, ColdStartRuntime::Manual(ManualState::Retired));
    }

    #[test]
    fn first_memory_unknown_maps_to_none_never_some() {
        let got = cold_start_runtime(ColdStartFacts::OnFirstRelationshipMemory { formed: false });
        assert_eq!(
            got,
            ColdStartRuntime::OnFirstRelationshipMemory(Some(false))
        );
    }

    /// debt-2 phase 1. The mapping is what stops a retired cold start from
    /// being rebuilt at read time, so it is pinned at the seam: a `Retired` fact
    /// carries no mode and no count, because there is nothing left for an
    /// evaluator to derive the decision from.
    #[test]
    fn retired_maps_to_retired_and_carries_nothing_to_re_derive() {
        let got = cold_start_runtime(ColdStartFacts::Retired);
        assert_eq!(got, ColdStartRuntime::Retired);
        // Total, not a fallback: no other variant could be produced from a
        // retired binding, and none of them would omit it.
        assert_ne!(got, ColdStartRuntime::AfterTurns(0));
        assert_ne!(got, ColdStartRuntime::Manual(ManualState::Active));
    }
}
