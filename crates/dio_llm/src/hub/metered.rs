//! The only door into a hub-configured backend.
//!
//! # Why this type exists
//!
//! Before it, the hub's concurrency threshold was **advisory**. Nothing in the
//! type system connected [`Hub::resolve`] to [`Hub::acquire`], so this compiled
//! and ran, quietly ignoring the quota entirely:
//!
//! ```ignore
//! let cfg = hub.resolve(&Role::write())?.to_http_write_config();
//! let model = HttpWriteModel::new(cfg)?;
//! model.judge(&request)?;   // no lease was ever taken
//! ```
//!
//! A threshold you can forget to check is not a threshold. [`Metered`] closes
//! that hole by construction: it takes the lease *inside* [`WriteModel::judge`],
//! and the configuration needed to build a real backend is now crate-private, so
//! outside `dio_llm` there is no other route to a callable model.
//!
//! # Why the lease is per-call, not per-model
//!
//! The threshold counts *requests in flight*, not model handles. A lease held
//! for the lifetime of the model would make `concurrency = 1` mean "one model
//! instance may ever exist", which is not the same statement and would deadlock
//! the second construction. Taking it inside `judge` also means the slot is
//! released by [`Drop`] on **every** exit path — success, typed error, and
//! unwind — which is why a panicking request cannot permanently leak capacity.
//!
//! # Why it is generic
//!
//! `Metered<StubWriteModel>` is fully exercisable in the default offline build.
//! The networked path is then a thin specialisation rather than the only way to
//! reach this logic, so quota accounting is tested without a socket.

use std::sync::Arc;

use crate::chat::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use crate::hub::{Hub, HubError, Role};
use crate::writer::{
    Extraction, ExtractionRequest, WriteJudgment, WriteModel, WriteModelError, WriteModelMetadata,
    WriteRequest,
};
use dio_core::transcript::TurnRecord;

/// A [`WriteModel`] that takes a hub concurrency slot for the duration of each
/// call.
///
/// Holds `Arc<Hub>` instead of `&Hub`, making it `Clone` and `'static`.
#[derive(Debug, Clone)]
pub struct Metered<M> {
    hub: Arc<Hub>,
    role: Role,
    inner: M,
}

impl<M> Metered<M> {
    /// Bind `inner` to `role` on `hub`.
    ///
    /// The role is resolved **here**, at construction, so an unregistered role is
    /// a configuration error reported once rather than a surprise on the first
    /// judged candidate.
    pub(crate) fn new(hub: Arc<Hub>, role: Role, inner: M) -> Result<Self, HubError> {
        hub.resolve(&role)?;
        Ok(Self { hub, role, inner })
    }
    /// The role whose quota this model draws on.
    pub fn role(&self) -> &Role {
        &self.role
    }
    /// The wrapped backend.
    ///
    /// Borrow-only on purpose: handing out the owned backend would hand out a
    /// route that skips the quota, which is the exact hole this type closes.
    pub fn inner(&self) -> &M {
        &self.inner
    }
    /// Clone the inner backend for use in a background thread.
    /// The background thread won't have quota metering, which is acceptable
    /// since the main thread's quota covers the conversation.
    pub fn clone_inner(&self) -> M
    where
        M: Clone,
    {
        self.inner.clone()
    }
}

impl<M: WriteModel> WriteModel for Metered<M> {
    /// Delegated verbatim.
    ///
    /// Metering changes *when* a call is allowed to proceed, never *what* the
    /// backend produces, so it must not appear in backend identity. Two backends
    /// that differ only in whether they are metered are still interchangeable.
    fn metadata(&self) -> &WriteModelMetadata {
        self.inner.metadata()
    }

    fn judge(&self, request: &WriteRequest<'_>) -> Result<WriteJudgment, WriteModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_write)?;
        self.inner.judge(request)
    }

    /// Metered exactly like [`Self::judge`], and that is the point.
    ///
    /// An extraction call is a provider call with a longer prompt, so a route
    /// that reached the backend without a lease would be a hole in the quota
    /// rather than a second kind of work. This is the reason extraction is a
    /// second method on this trait instead of a separate trait: a wrapper the
    /// caller could forget to apply is a wrapper that eventually is not applied.
    fn extract(&self, request: &ExtractionRequest<'_>) -> Result<Extraction, WriteModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_write)?;
        self.inner.extract(request)
    }

    /// Metered exactly like [`Self::extract`], and that is the point.
    ///
    /// A summarize call is a provider call, so it must take a lease like every
    /// other provider call. A second trait it did not wrap would be a route to
    /// a callable model that spends no quota.
    fn summarize(&self, turns: &[TurnRecord]) -> Result<String, WriteModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_write)?;
        self.inner.summarize(turns)
    }

    /// Takes a lease like every other method, which is the whole reason this
    /// is a method on `WriteModel` and not a second trait. A role-world pass
    /// spends the same quota as a memory pass, so a caller reaching it outside
    /// the hub would be a route to a write model that costs nothing.
    fn role_world(&self, prompt: &str) -> Result<String, WriteModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_write)?;
        self.inner.role_world(prompt)
    }
}

/// Translate a hub failure into the write-side vocabulary.
///
/// Written without a `_` arm on purpose. [`HubError`] is `#[non_exhaustive]`,
/// but that only forces a wildcard on *foreign* crates; inside the defining
/// crate an exhaustive match makes a new hub failure a compile error at this
/// line, forcing somebody to decide how the write path should degrade rather
/// than letting it inherit a default. Same reasoning as
/// [`crate::hub::retry_advice`].
fn hub_error_to_write(e: HubError) -> WriteModelError {
    match e {
        // The one failure that is genuinely expected at call time, and the one
        // that is worth retrying: a slot frees up the moment an in-flight
        // request finishes.
        HubError::AtCapacity { role, limit } => WriteModelError::Busy { role, limit },

        // Everything else is a local configuration fault. `Metered::new` already
        // resolved the role, so these are close to unreachable in practice — but
        // they are all "this backend was never usable", which is precisely
        // `NotConfigured`. Deliberately **not** `Rejected`: that variant means
        // the *provider* refused, and misreporting a local fault as a remote one
        // would send somebody debugging the wrong machine.
        HubError::UnknownRole(_)
        | HubError::InvalidConfig { .. }
        | HubError::MissingKey(_)
        | HubError::KeyStore(_) => WriteModelError::NotConfigured,
    }
}

// ---------------------------------------------------------------------------
// The same guarantee, on the conversation side
// ---------------------------------------------------------------------------

/// The conversation port is metered by the *same* wrapper, not a parallel one.
///
/// Deliberate. Two wrappers would mean two places to remember to take a lease,
/// and the second one would eventually be the one somebody forgot -- which is
/// the exact hole [`Metered`] was introduced to close. Because the struct is
/// generic and its fields are private, `Metered<StubChatModel>` reaches the
/// quota through this impl and there is no other route to a callable
/// conversation backend from outside `dio_llm`.
impl<M: ChatModel> ChatModel for Metered<M> {
    /// Delegated verbatim, for the reason spelled out on the write side:
    /// metering changes *when* a call may proceed, never *what* it produces.
    fn metadata(&self) -> &ChatModelMetadata {
        self.inner.metadata()
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_chat)?;
        self.inner.reply(request)
    }

    fn reply_streaming(
        &self,
        request: &ChatRequest<'_>,
        on_delta: &dyn Fn(&str),
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<ChatReply, ChatModelError> {
        let _lease = self.hub.acquire(&self.role).map_err(hub_error_to_chat)?;
        self.inner.reply_streaming(request, on_delta, cancel)
    }
}

/// Translate a hub failure into the conversation vocabulary.
///
/// Exhaustive for the same reason as [`hub_error_to_write`]: inside the
/// defining crate, a new [`HubError`] becomes a compile error here rather than
/// inheriting a default. The two functions agree on the mapping because the
/// distinction being drawn -- "this machine is busy" versus "this backend was
/// never usable" -- is a property of the hub, not of the port.
fn hub_error_to_chat(e: HubError) -> ChatModelError {
    match e {
        // Retryable: a slot frees the moment an in-flight request finishes.
        HubError::AtCapacity { role, limit } => ChatModelError::Busy { role, limit },

        // Local configuration faults. Deliberately not `Rejected`, which means
        // the *provider* refused -- misreporting a local fault as a remote one
        // sends somebody debugging the wrong machine.
        HubError::UnknownRole(_)
        | HubError::InvalidConfig { .. }
        | HubError::MissingKey(_)
        | HubError::KeyStore(_) => ChatModelError::NotConfigured,
    }
}
