//! The repository-controlled compatibility class of a backend's output.
//!
//! This is a **registered type**, never a free-form runtime string: sharing a
//! profile requires naming a variant that exists in this source file, which can
//! only happen through review. Omitting it is impossible — every constructor
//! takes one explicitly.

use super::contract_id::UnverifiedRegistration;
use super::contract_v2::ContractV2Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OutputCompatibilityProfile {
    /// The deterministic in-repository test double. Test-only, forever.
    TestOnlyStubV1,
    /// Dense `f32`, L2-normalized e5-family output, verified compatible across
    /// the implementations listed in the profile registry documentation.
    E5DenseF32V1,
    /// A distinct implementation whose compatibility is not yet proven.
    Unverified(UnverifiedRegistration),
}

impl OutputCompatibilityProfile {
    /// Stable wire value used in the canonical encoding.
    pub fn code(self) -> u16 {
        match self {
            OutputCompatibilityProfile::TestOnlyStubV1 => 1,
            OutputCompatibilityProfile::E5DenseF32V1 => 2,
            OutputCompatibilityProfile::Unverified(r) => {
                UnverifiedRegistration::CODE_BASE + r.slot()
            }
        }
    }

    /// The single [`super::contract_id::ContractClass`] this profile may be used with.
    ///
    /// This is the structural half of "Stub must be unable to produce a
    /// production `ContractId`": even a test double that fills in a real model
    /// tuple cannot select a production profile.
    pub fn permitted_class(self) -> super::contract_id::ContractClass {
        use super::contract_id::ContractClass;

        match self {
            OutputCompatibilityProfile::TestOnlyStubV1 => ContractClass::TestOnly,
            OutputCompatibilityProfile::E5DenseF32V1 => ContractClass::Production,
            OutputCompatibilityProfile::Unverified(_) => ContractClass::Production,
        }
    }

    /// Whether compatibility has been proven and reviewed for this profile.
    ///
    /// An unverified profile is a perfectly valid identity — it simply builds
    /// its own derived cache instead of sharing one.
    pub fn is_compatibility_verified(self) -> bool {
        !matches!(self, OutputCompatibilityProfile::Unverified(_))
    }

    /// Resolve a wire code back to a registered profile.
    ///
    /// An unknown code is refused rather than tolerated, so a database or
    /// configuration value cannot invent a profile that no reviewer approved.
    pub fn from_code(code: u16) -> Result<Self, ContractV2Error> {
        match code {
            1 => Ok(OutputCompatibilityProfile::TestOnlyStubV1),
            2 => Ok(OutputCompatibilityProfile::E5DenseF32V1),
            c if c >= UnverifiedRegistration::CODE_BASE => {
                let slot = c - UnverifiedRegistration::CODE_BASE;
                UnverifiedRegistration::new(slot)
                    .map(OutputCompatibilityProfile::Unverified)
                    .map_err(|_| ContractV2Error::UnregisteredProfile { code })
            }
            _ => Err(ContractV2Error::UnregisteredProfile { code }),
        }
    }
}
