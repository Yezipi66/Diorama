//! Write- and recipient-authority tags recorded on every formal Memory (§9).
//!
//! These two orthogonal enums answer two different audit questions:
//!
//! - [`WriteAuthority`] — *how* a write was authorized (which of the three
//!   tiers). It is recorded on every formal Memory and revision.
//! - [`RecipientAuthority`] — *why* a particular character was a legitimate
//!   recipient of the knowledge (upstream knowledge visibility vs. an explicit
//!   user force-write).
//!
//! They are independent: a force write is authorized by the user
//! ([`WriteAuthority::SlashCommand`] / [`WriteAuthority::ExplicitIntentConfirmed`])
//! and its recipient authority is [`RecipientAuthority::ExplicitUserForceWrite`],
//! whereas an ordinary promoted Proposal is [`WriteAuthority::Lazy`] with
//! [`RecipientAuthority::UpstreamKnowledgeVisibility`].

use serde::{Deserialize, Serialize};

/// How a write was authorized — the three write-authority tiers (§7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum WriteAuthority {
    /// System "maybe worth it": becomes a `PendingGate` Proposal, value-gated.
    Lazy,
    /// A natural-language request, **confirmed in the frontend** before the API.
    ExplicitIntentConfirmed,
    /// A `/remember` or `/mem` slash command: deterministic user authorization.
    SlashCommand,
}

impl WriteAuthority {
    /// Whether this authority denotes a user force-write (bypasses the value
    /// gate). True for the two explicit tiers, false for [`WriteAuthority::Lazy`].
    pub fn is_force_write(&self) -> bool {
        matches!(
            self,
            WriteAuthority::ExplicitIntentConfirmed | WriteAuthority::SlashCommand
        )
    }
}

/// Why a character was a legitimate recipient of a Memory (§9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum RecipientAuthority {
    /// Automatic Recorder path: authorized by upstream knowledge visibility (§3).
    UpstreamKnowledgeVisibility,
    /// Force-write path: authorized by explicit user authorization (§7 tiers 2/3).
    ExplicitUserForceWrite,
}
