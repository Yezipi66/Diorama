//! Rendered input — B3b (A2 Step 5 + Step 6).
//!
//! B3b turns the B3a-ordered [`RenderNode`] list into a provider-neutral
//! [`RenderedInput`]. It performs exactly two contract steps:
//! - Step 5 — budget compression, which is a **no-op pass-through** in MVP
//!   (no real compression, no truncation, no tokenizer, no budget);
//! - Step 6 — render, which is **identity passthrough**: one segment per node,
//!   `segment.text = node.text` verbatim, `segment.label = node.path`.
//!
//! B3b consumes the B3a ordered node list ONLY. It never re-flattens, never
//! reorders, never filters, never merges, and never fabricates an empty segment.
//! It does NOT read the CharacterCard, does NOT project CharacterCard ->
//! CharacterScope, does NOT implement a provider adapter or prompt template, and
//! does NOT produce a single prompt blob. Those are later tasks.
//!
//! The result is provider-neutral: it is not bound to OpenAI / Anthropic or any
//! specific wire format. Turning segments into a concrete provider payload
//! (role mapping, message envelopes) is a later provider-adapter task.

use serde::{Deserialize, Serialize};

use crate::composer::{self, ComposeError, RenderNode};
use crate::runtime_input::RuntimeInput;
use crate::scope::TurnSpeaker;

/// One rendered segment, provider-neutral and deliberately thin.
///
/// `label` is a stable identifier (the source node's `path`) that keeps the
/// output observable and golden-friendly; `text` is the node's content copied
/// verbatim. Priority / Compressibility are intentionally absent — those are
/// Composer *ordering* metadata already consumed in B3a, not rendered output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedSegment {
    pub label: String,
    pub text: String,
    /// Speaker attribution, carried through verbatim from the source node.
    ///
    /// `skip_serializing_if` keeps every non-conversation segment byte-identical
    /// to what it serialized to before turns existed, so this addition does not
    /// disturb unrelated goldens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<TurnSpeaker>,
}

/// The provider-neutral composed input: an ordered list of independent segments.
///
/// `current_user_input` is always its own segment (never merged into a blob);
/// segment order matches the B3a ordered node list exactly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedInput {
    pub segments: Vec<RenderedSegment>,
}

/// Step 5 placeholder — a no-op pass-through.
///
/// This is NOT the final compression abstraction. Real compression / budgeting /
/// tokenizer are out of scope for B3b and belong to a later task. MVP keeps this
/// an exact identity: it returns the nodes unchanged, never truncating, never
/// rewriting, and never dropping anything.
fn noop_compress(nodes: &[RenderNode]) -> Vec<RenderNode> {
    nodes.to_vec()
}

/// B3b core (Step 6): map an already-ordered node list to a [`RenderedInput`].
///
/// Pure, order-preserving 1:1 mapping — no sort, no filter, no merge. Each
/// segment is `{ label: node.path, text: node.text }`, the text copied verbatim
/// (no trim, no whitespace normalization, no rewrite). This function takes the
/// ordered nodes as-is and never re-flattens or reorders them.
#[must_use]
pub fn rendered_from_ordered(nodes: &[RenderNode]) -> RenderedInput {
    let segments = nodes
        .iter()
        .map(|n| RenderedSegment {
            label: n.path.clone(),
            text: n.text.clone(),
            speaker: n.speaker.clone(),
        })
        .collect();
    RenderedInput { segments }
}

/// Full B3b pipeline: `RuntimeInput` -> provider-neutral [`RenderedInput`].
///
/// Consumes the B3a ordered node list via [`composer::ordered`] (which owns
/// flatten + U-shape ordering), passes it through the Step 5 no-op, then renders
/// it. Pure and deterministic: the same `RuntimeInput` yields the same
/// `RenderedInput`. Surfaces [`ComposeError`] only from the B3a ordering step.
pub fn rendered(input: &RuntimeInput) -> Result<RenderedInput, ComposeError> {
    let nodes = composer::ordered(input)?;
    let nodes = noop_compress(&nodes);
    Ok(rendered_from_ordered(&nodes))
}
