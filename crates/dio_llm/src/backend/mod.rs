//! Write-model backends.
//!
//! Same layout as `dio_retrieval::embedding`: a deterministic stub that is
//! always available, and a heavyweight real backend behind a feature flag. The
//! default build compiles only the stub, so the whole write path stays testable
//! with no network and no async runtime.

pub mod stub;
pub mod stub_chat;

#[cfg(feature = "llm-http")]
pub mod http;

#[cfg(feature = "llm-http")]
pub mod http_chat;
