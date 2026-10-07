//! Contract v2 identity types: [`ContractIdV2`], [`ContractClass`],
//! [`UnverifiedRegistration`], and the domain tags / schema version constants.
//!
//! These are the frozen, canonical-encoding pieces of contract identity —
//! everything that participates in the SHA-256 digest that becomes a
//! [`ContractIdV2`].

use super::contract_v2::ContractV2Error;

/// Fixed domain-separation tag for the canonical v2 contract encoding.
pub const CONTRACT_V2_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_CONTRACT/v2\x00";

/// Current embedding-contract schema version.
///
/// v1 is [`super::metadata::CONTRACT_SCHEMA_VERSION`] (`1`) and remains frozen
/// for the historical freeze tests; this is the incremented current value.
pub const CONTRACT_SCHEMA_VERSION_V2: u16 = 2;

/// Fixed domain-separation tag for the canonical v2 preprocessing encoding.
pub const PREPROCESSING_V2_DOMAIN_TAG: &[u8] = b"DIORAMA/EMB_PREPROC/v2\x00";

/// Preprocessing descriptor schema version.
///
/// `3` adds [`DOCUMENT_ASSEMBLY_VERSION`] to the canonical encoding, so every
/// `PreprocessingId` — and therefore every `ContractId` and every `VectorKey` —
/// changes when document assembly changes.
pub const PREPROCESSING_SCHEMA_VERSION_V2: u16 = 3;

/// Version of the **document assembly template** — how a stored memory becomes
/// the string handed to the embedder.
///
/// `1` = `MemoryContent::embedding_text()`: `"[category1 category2] " + body`, with the
/// prefix empty when there are no categories.
///
/// # Why this is a constant and not a descriptor field
///
/// Assembly is a property of *this build*, not of the backend: every adapter,
/// stub or ONNX, assembles documents the same way. Making it a field would
/// force every construction site to repeat the same value and would let two
/// descriptors disagree about something that cannot actually differ.
///
/// # Why it must exist at all
///
/// `VectorKey` identity is `(revision_id, contract_id)`. Editing the assembly
/// template changes the embedded text of **every** memory, but if the template
/// were not part of the contract identity, `VectorKey` would stay byte-identical
/// and the system would keep serving vectors built from the *old* template —
/// silently, with no error and no cache miss. Folding this constant into
/// [`super::descriptor::PreprocessingDescriptorV2::canonical_bytes`] makes that
/// failure impossible: a template change that forgets this bump is caught by
/// the frozen-identity tests instead of by wrong answers in production.
///
/// **Bump this whenever `embedding_text()` or `anchor_prefix()` changes** —
/// including changes to the brackets or the separator.
pub const DOCUMENT_ASSEMBLY_VERSION: u16 = 1;

/// Production versus test-only separation, hashed as the first content field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContractClass {
    /// A real model whose assets were verified on disk.
    Production,
    /// A deterministic test double. **Never** a semantic claim (JI-8).
    TestOnly,
}

impl ContractClass {
    /// Stable wire value used in the canonical encoding.
    pub fn code(self) -> u16 {
        match self {
            ContractClass::Production => 1,
            ContractClass::TestOnly => 2,
        }
    }
}

/// A reserved registration slot for an implementation whose output
/// compatibility has **not** yet been proven.
///
/// Reserving a slot is a reviewed source change. Two different unverified
/// implementations take two different slots, so they never accidentally share a
/// [`ContractIdV2`] and therefore never share cached vectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnverifiedRegistration(u16);

impl UnverifiedRegistration {
    /// Slots reserved in this repository. Adding an entry is a reviewed change.
    ///
    /// Slot numbers are opaque registration handles, not backend names: nothing
    /// about the implementation leaks into the identity beyond "a distinct,
    /// not-yet-verified implementation".
    pub const RESERVED_SLOTS: &'static [u16] = &[1, 2, 3, 4];

    /// Highest slot the encoding can carry without colliding with a verified
    /// profile code.
    const MAX_SLOT: u16 = 9_999;

    /// Wire-code base for unverified registrations.
    pub(crate) const CODE_BASE: u16 = 40_000;

    /// Take a reserved slot, refusing anything not registered in source.
    pub fn new(slot: u16) -> Result<Self, ContractV2Error> {
        if slot > Self::MAX_SLOT || !Self::RESERVED_SLOTS.contains(&slot) {
            return Err(ContractV2Error::UnregisteredSlot { slot });
        }
        Ok(UnverifiedRegistration(slot))
    }

    /// The reserved slot number.
    pub fn slot(self) -> u16 {
        self.0
    }
}

/// A stable scalar identifier for one normalized v2 embedding contract.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContractIdV2(pub String);
