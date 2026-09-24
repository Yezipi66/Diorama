//! Tokenization for the ONNX e5-small backend.
//!
//! Wraps a HuggingFace `tokenizers::Tokenizer` to produce batched, padded
//! `input_ids` and `attention_mask` matrices for the ONNX session.

use std::path::Path;

use crate::embedding::EmbeddingError;

/// Wraps a HuggingFace `tokenizers::Tokenizer` for the e5-small backend.
///
/// Provides batched tokenization with longest-in-batch padding, producing
/// `input_ids` and `attention_mask` matrices suitable for feeding into the
/// ONNX session.
pub struct TokenizerWrapper {
    inner: tokenizers::Tokenizer,
}

impl TokenizerWrapper {
    /// Load a tokenizer from a `tokenizer.json` file.
    pub fn from_file(path: &Path) -> Result<Self, EmbeddingError> {
        let inner = tokenizers::Tokenizer::from_file(path)
            .map_err(|e| EmbeddingError::RuntimeInit(super::safe_msg(&e.to_string())))?;
        Ok(Self { inner })
    }

    /// Tokenize `prefix + text` for every input and build **batched**, longest-
    /// in-batch-padded `input_ids` and `attention_mask` matrices (row-major
    /// `[batch, seq]`, `i64`).
    ///
    /// Returns `(ids, mask, batch, seq)`. Determinism holds regardless of batch
    /// size (padding is to the longest member; masked positions never contribute
    /// downstream, see [`crate::embedding::pooling::mean_pool`]).
    pub fn build_batch_inputs(
        &self,
        prefix: &str,
        texts: &[&str],
    ) -> Result<(Vec<i64>, Vec<i64>, usize, usize), EmbeddingError> {
        let batch = texts.len();
        let mut per_ids: Vec<Vec<i64>> = Vec::with_capacity(batch);
        let mut per_mask: Vec<Vec<i64>> = Vec::with_capacity(batch);
        let mut seq = 0usize;
        for t in texts {
            let input = format!("{prefix}{t}");
            let enc = self.inner.encode(input, true).map_err(|e| {
                EmbeddingError::DocumentEmbedFailed(super::safe_msg(&e.to_string()))
            })?;
            let ids: Vec<i64> = enc.get_ids().iter().map(|&x| x as i64).collect();
            let mask: Vec<i64> = enc.get_attention_mask().iter().map(|&x| x as i64).collect();
            seq = seq.max(ids.len());
            per_ids.push(ids);
            per_mask.push(mask);
        }
        // Longest-in-batch right padding (PaddingBehavior::LongestInBatch).
        let mut ids = vec![0i64; batch * seq];
        let mut mask = vec![0i64; batch * seq];
        for (b, (row_ids, row_mask)) in per_ids.iter().zip(per_mask.iter()).enumerate() {
            for (s, &v) in row_ids.iter().enumerate() {
                ids[b * seq + s] = v;
            }
            for (s, &v) in row_mask.iter().enumerate() {
                mask[b * seq + s] = v;
            }
        }
        Ok((ids, mask, batch, seq))
    }
}
