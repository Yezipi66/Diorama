//! Tensor I/O discovery for the ONNX backend.
//!
//! Types for describing and inspecting the input/output contract of a loaded
//! ONNX model. The run path binds tensors by the discovered input names rather
//! than hardcoding them.

/// Canonical BERT-family input tensor names. Used **only** to bind a discovered
/// input name to the tensor this backend can supply; the set of inputs a run
/// actually receives is driven by [`ModelIoContract::input_names`] discovered
/// from the real session — never assumed. An input the model requires that is
/// not one of these is a narrowly-defined, typed blocker (`RuntimeInit`), not a
/// guess.
pub(crate) const INPUT_IDS_NAMES: &[&str] = &["input_ids"];
pub(crate) const ATTENTION_MASK_NAMES: &[&str] = &["attention_mask"];
pub(crate) const TOKEN_TYPE_NAMES: &[&str] = &["token_type_ids"];

/// A best-effort description of one ONNX Session input/output tensor.
///
/// Names are always available; element type and dimensions are captured where
/// the runtime exposes them and are otherwise `None`. This type carries **no**
/// filesystem path and is the safe surface Hermes prints during WSL inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TensorSpec {
    pub name: String,
    /// Element type as reported by the runtime (e.g. `"i64"`, `"f32"`), when
    /// available.
    pub element_type: Option<String>,
    /// Declared dimensions; `None` entries are dynamic/unknown axes.
    pub dimensions: Option<Vec<Option<i64>>>,
}

/// The discovered input/output contract of the loaded ONNX model.
///
/// Produced by [`crate::embedding::real::backend::OnnxE5SmallBackend::inspect_io`]
/// from the real session — it is how the backend adapts to the actual export
/// instead of hardcoding tensor names, arities, or shapes (Plan §C). Hermes
/// reports this verbatim during WSL inspection; the run path binds tensors by
/// the discovered input names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelIoContract {
    pub inputs: Vec<TensorSpec>,
    pub outputs: Vec<TensorSpec>,
}

impl ModelIoContract {
    /// The discovered input tensor names, in model order.
    pub fn input_names(&self) -> Vec<&str> {
        self.inputs.iter().map(|t| t.name.as_str()).collect()
    }

    /// The discovered output tensor names, in model order.
    pub fn output_names(&self) -> Vec<&str> {
        self.outputs.iter().map(|t| t.name.as_str()).collect()
    }

    /// A path-free, human-readable summary for the WSL inspection report.
    pub fn describe(&self) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let _ = writeln!(s, "inputs:");
        for t in &self.inputs {
            let _ = writeln!(
                s,
                "  - {} type={:?} dims={:?}",
                t.name, t.element_type, t.dimensions
            );
        }
        let _ = writeln!(s, "outputs:");
        for t in &self.outputs {
            let _ = writeln!(
                s,
                "  - {} type={:?} dims={:?}",
                t.name, t.element_type, t.dimensions
            );
        }
        s
    }
}

/// Which known role a discovered input name plays.
pub(crate) enum InputRole {
    Ids,
    Mask,
    TokenType,
    Unknown,
}

pub(crate) fn classify_input(name: &str) -> InputRole {
    if INPUT_IDS_NAMES.contains(&name) {
        InputRole::Ids
    } else if ATTENTION_MASK_NAMES.contains(&name) {
        InputRole::Mask
    } else if TOKEN_TYPE_NAMES.contains(&name) {
        InputRole::TokenType
    } else {
        InputRole::Unknown
    }
}
