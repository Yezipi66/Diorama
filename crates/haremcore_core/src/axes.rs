//! Rendering axes — B1 skeleton types.
//!
//! Three orthogonal axes (JI-3): a node's **Scope** (structural position, given
//! by its place in the `RuntimeInput` tree), its **Priority** (attention), and
//! its **Compressibility** (transport property) are three independent facts.
//! None is derived from another. `Priority` deliberately does NOT name any
//! Scope, to avoid coupling Priority to Scope.
//!
//! B1 defines these as types only — no behavior. The Composer consumes them:
//! B3a ([`crate::composer`]) uses them for effective annotation and U-shape
//! ordering; compression / budgeting remain later tasks.

use serde::{Deserialize, Serialize};

/// Attention priority (U-shape rendering metadata). Six bands.
///
/// Head bands are the stable anchors at the top of composed input; `Tail` is the
/// high-attention slot next to generation. `Middle`/`Low` are the low-attention
/// middle. NOTE: band names do not reference any Scope (JI-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    HeadP0,
    HeadP1,
    HeadP2,
    Middle,
    Low,
    Tail,
}

/// Whether a node may be compressed by the Composer, and how aggressively.
///
/// Semantics:
/// - `Forbidden`: never compress (e.g. `current_user_input`, `handshake_protocol`,
///   `output_format_contract`).
/// - `Low`: normally not compressed; only very conservative handling under
///   extreme token pressure.
/// - `Compressible`: may be compressed by the Composer, but compression must not
///   change semantic priority.
/// - `Summarizable`: already summary/candidate-like; may be summarized or trimmed
///   more aggressively.
///
/// B1 defines the type only; no compression algorithm is implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compressibility {
    Forbidden,
    Low,
    Compressible,
    Summarizable,
}

/// Marker trait for renderable node payloads that MAY be compressed by a future
/// Composer (B3).
///
/// Types that must never be compressed — most importantly
/// [`crate::scope::CurrentUserInput`] — deliberately do **not** implement this
/// trait. A future compression interface shaped like
/// `fn compress<T: Compressible>(node: T) -> T` can therefore never accept
/// `CurrentUserInput`, enforcing JI-2 at the type level with no runtime check
/// and no extra test dependency.
pub trait Compressible {}

/// A renderable node wrapped with its two rendering axes.
///
/// `priority` and `compressibility` are stored as independent fields (JI-3): the
/// wrapper never derives one axis from the other, nor from the node's Scope.
/// Annotation is rendering metadata, not domain content — it wraps a payload,
/// it is not the payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotated<T> {
    pub node: T,
    pub priority: Priority,
    pub compressibility: Compressibility,
}

impl<T> Annotated<T> {
    pub fn new(node: T, priority: Priority, compressibility: Compressibility) -> Self {
        Self {
            node,
            priority,
            compressibility,
        }
    }
}
