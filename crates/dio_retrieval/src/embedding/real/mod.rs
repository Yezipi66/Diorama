//! Real offline embedding backends (feature `semantic-onnx`).
//!
//! **UNVERIFIED in the authoring sandbox** — there is no Rust toolchain, no
//! network, and no model artifact here. This module is the runtime-selection
//! **spike** required by authorization C-1: it must be built and run in the
//! authoritative WSL environment against a caller-provided local model directory
//! before any runtime is selected or model recommended.
//!
//! The first spike candidate is `intfloat/multilingual-e5-small` on ONNX Runtime
//! (`ort`) + `tokenizers`. Candle is a documented alternative; if neither runtime
//! can load the real model cleanly under the α constraints, the spike must report
//! a no-go rather than broaden scope.

pub mod backend;
pub mod onnx;
pub mod tensor_io;
pub mod tokenizer;

// Re-export everything from onnx so the public API is identical.
pub use onnx::*;
