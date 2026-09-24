//! Proof that a set of model assets was read from disk and content-hashed.
//!
//! This type is **sealed**: its only public constructor is
//! [`VerifiedModelAssets::from_files`], which must successfully read every named
//! file. A backend cannot fabricate one from a fingerprint string, so a test
//! double cannot claim verified production assets.

use std::fs;
use std::path::PathBuf;

use super::contract_v2::ContractV2Error;
use super::metadata::{hex_sha256, ArtifactFingerprint};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedModelAssets {
    fingerprint: ArtifactFingerprint,
    file_count: usize,
}

impl VerifiedModelAssets {
    /// Hash every listed asset file and seal the resulting fingerprint.
    ///
    /// `files` pairs a **content-role label** (e.g. `"model.onnx"`) with the
    /// local path to read. The path is only *how* the bytes are located; it
    /// never enters the fingerprint or the contract identity.
    pub fn from_files(files: &[(String, PathBuf)]) -> Result<Self, ContractV2Error> {
        if files.is_empty() {
            return Err(ContractV2Error::NoModelAssets);
        }
        let mut hashed = Vec::with_capacity(files.len());
        for (logical_name, path) in files {
            let bytes = fs::read(path).map_err(|_| ContractV2Error::AssetUnreadable {
                logical_name: logical_name.clone(),
            })?;
            hashed.push((logical_name.clone(), hex_sha256(&bytes)));
        }
        Ok(VerifiedModelAssets {
            fingerprint: ArtifactFingerprint::from_files(&hashed),
            file_count: files.len(),
        })
    }

    /// The sealed content fingerprint of the verified assets.
    pub fn fingerprint(&self) -> &ArtifactFingerprint {
        &self.fingerprint
    }

    /// How many asset files were verified.
    pub fn file_count(&self) -> usize {
        self.file_count
    }

    /// Seal a known fingerprint **for the in-module freeze tests only**.
    ///
    /// Kept `#[cfg(test)]` so the production seal has exactly one constructor.
    /// The frozen golden must be derived from the historical fixture
    /// fingerprint, which no reproducible on-disk file can reconstruct.
    #[cfg(test)]
    pub(crate) fn sealed_for_tests(fingerprint: ArtifactFingerprint, file_count: usize) -> Self {
        VerifiedModelAssets {
            fingerprint,
            file_count,
        }
    }
}
