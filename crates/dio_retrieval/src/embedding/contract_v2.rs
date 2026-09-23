//! Embedding **Contract v2** — the shared spine that the submodules compose.
//!
//! This module keeps the parts that are needed by *all* other pieces:
//! - [`ContractV2Error`] (the construction-refusal error type)
//! - [`ContractProvenance`] (non-identity diagnostics)
//! - [`EmbeddingContractProvider`] (the backend-neutral seam)
//! - [`assets_in_dir`] helper
//!
//! Concrete identity pieces live in the submodules:
//! - [`super::contract_id`] — [`ContractIdV2`], domain tags, schema versions
//! - [`super::descriptor`] — [`ContractDescriptorV2`], [`EffectiveEmbeddingContractV2`]
//! - [`super::compatibility`] — [`OutputCompatibilityProfile`]
//! - [`super::assets`] — [`VerifiedModelAssets`]
//!
//! Re-exports of all previously-defined-in-this-module types are kept so that
//! existing `contract_v2::Type` paths continue to resolve.

use std::path::{Path, PathBuf};

// Re-export all types that were previously defined here so existing
// `contract_v2::Type` paths keep resolving.
pub use super::assets::VerifiedModelAssets;
pub use super::compatibility::OutputCompatibilityProfile;
pub use super::contract_id::ContractClass;
pub use super::contract_id::ContractIdV2;
pub use super::contract_id::UnverifiedRegistration;
pub use super::contract_id::CONTRACT_SCHEMA_VERSION_V2;
pub use super::contract_id::CONTRACT_V2_DOMAIN_TAG;
pub use super::contract_id::DOCUMENT_ASSEMBLY_VERSION;
pub use super::contract_id::PREPROCESSING_SCHEMA_VERSION_V2;
pub use super::contract_id::PREPROCESSING_V2_DOMAIN_TAG;
pub use super::descriptor::ContractDescriptorV2;
pub use super::descriptor::EffectiveEmbeddingContractV2;
pub use super::descriptor::PreprocessingDescriptorV2;
pub use super::descriptor::PreprocessingId;

/// A typed failure while constructing a v2 contract.
///
/// Every variant is a *construction refusal*: an invalid contract is never
/// built, so an invalid [`super::contract_id::ContractIdV2`] can never reach
/// persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContractV2Error {
    /// A model asset file could not be read while sealing
    /// [`super::assets::VerifiedModelAssets`].
    AssetUnreadable {
        /// The content-role label of the asset (never a filesystem path).
        logical_name: String,
    },
    /// [`super::assets::VerifiedModelAssets::from_files`] was given no files.
    NoModelAssets,
    /// A mandatory identity string was empty.
    EmptyField {
        /// Which canonical field was empty.
        field: &'static str,
    },
    /// `output_dimension` was zero.
    ZeroDimension,
    /// The requested profile is not registered in this repository.
    UnregisteredProfile {
        /// The rejected wire code.
        code: u16,
    },
    /// The profile and the contract class disagree.
    ///
    /// A production contract can never carry a test-only profile, and a
    /// test-only contract can never carry a production profile.
    ProfileClassMismatch {
        /// Stable wire code of the class that was requested.
        class_code: u16,
        /// Stable wire code of the profile that was requested.
        profile_code: u16,
    },
    /// An unverified-implementation registration slot is not reserved in source.
    UnregisteredSlot {
        /// The rejected slot number.
        slot: u16,
    },
}

impl std::fmt::Display for ContractV2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AssetUnreadable { logical_name } => {
                write!(
                    f,
                    "embedding contract: model asset {logical_name} unreadable"
                )
            }
            Self::NoModelAssets => write!(f, "embedding contract: no model assets supplied"),
            Self::EmptyField { field } => {
                write!(f, "embedding contract: field {field} must not be empty")
            }
            Self::ZeroDimension => write!(f, "embedding contract: output dimension must be > 0"),
            Self::UnregisteredProfile { code } => write!(
                f,
                "embedding contract: output compatibility profile {code} is not registered"
            ),
            Self::ProfileClassMismatch {
                class_code,
                profile_code,
            } => write!(
                f,
                "embedding contract: profile {profile_code} is not permitted for class {class_code}"
            ),
            Self::UnregisteredSlot { slot } => write!(
                f,
                "embedding contract: unverified registration slot {slot} is not reserved"
            ),
        }
    }
}

impl std::error::Error for ContractV2Error {}

/// Non-identity diagnostic facts about the concrete runtime that produced a
/// contract.
///
/// **Never hashed.** Everything the Owner's decision excludes from identity —
/// backend name, engine and library versions, dynamic-library hash, OS,
/// architecture, driver, hostname, install path, build timestamp, temporary
/// paths, observed execution provider — belongs here. Attaching or changing a
/// provenance record leaves the [`super::contract_id::ContractIdV2`]
/// bit-identical, so a runtime upgrade does not invalidate cached vectors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContractProvenance {
    entries: Vec<(String, String)>,
}

impl ContractProvenance {
    /// An empty provenance record.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one diagnostic fact, replacing any previous value for `key`.
    pub fn with(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let key = key.into();
        let value = value.into();
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.entries.push((key, value)),
        }
        self.entries.sort();
        self
    }

    /// Look up one recorded fact.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// All recorded facts, sorted by key.
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }
}

/// The backend-neutral seam through which any implementation or plugin exposes
/// one normalized effective contract.
///
/// Generic contract code derives the [`super::contract_id::ContractIdV2`] from
/// the returned contract; it never inspects the implementation. Nothing in this
/// trait names a runtime, a model family, or a provider.
pub trait EmbeddingContractProvider {
    /// The normalized effective embedding contract of this implementation.
    fn effective_contract(&self) -> &super::descriptor::EffectiveEmbeddingContractV2;

    /// Non-identity diagnostics about the concrete runtime. Default: empty.
    fn provenance(&self) -> ContractProvenance {
        ContractProvenance::new()
    }

    /// The stable identity derived from the normalized contract.
    ///
    /// Provided, not overridable in spirit: every implementation reaches its
    /// identity through the same generic derivation.
    fn contract_id_v2(&self) -> super::contract_id::ContractIdV2 {
        self.effective_contract().contract_id()
    }
}

/// Build the model-asset list for
/// [`super::assets::VerifiedModelAssets::from_files`] from a model directory
/// and a set of content-role file names.
///
/// A convenience for backends that keep all assets in one caller-supplied
/// directory (D-2: the caller always supplies the path; nothing is downloaded).
pub fn assets_in_dir(dir: &Path, logical_names: &[&str]) -> Vec<(String, PathBuf)> {
    logical_names
        .iter()
        .map(|name| ((*name).to_string(), dir.join(name)))
        .collect()
}
