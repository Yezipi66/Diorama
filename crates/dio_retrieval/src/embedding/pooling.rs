//! Model-agnostic pooling, normalization, and output validation for real
//! embedding backends (B6c2-β).
//!
//! These are **pure functions** with no model, no `ort`, and no filesystem
//! dependency. They are compiled and unit-tested under the crate's **default**
//! features, so ordinary CI (`cargo test --workspace`) covers the deterministic
//! embedding math independently of the ONNX runtime. The `semantic-onnx` ONNX
//! backend ([`crate::embedding::real::onnx`]) consumes them for the last-hidden →
//! sentence-vector reduction, but the math is verified here without any model.
//!
//! Layout convention (row-major, contiguous innermost dimension):
//! - a `[batch, seq, hidden]` last-hidden tensor is a flat `&[f32]` of length
//!   `batch * seq * hidden`, `hidden` contiguous per token, `seq` tokens per row;
//! - an attention mask is a flat `&[i64]` of length `batch * seq` (`0` = padding,
//!   non-zero = real token);
//! - a pooled `[batch, hidden]` buffer is a flat `Vec<f32>` of length
//!   `batch * hidden`.
//!
//! Determinism: fixed summation order, no randomness, no map iteration. A
//! zero-mask row and any shape disagreement are **integrity failures**, never a
//! silent zero vector.

/// A typed, model-free pooling/validation failure.
///
/// The ONNX backend maps each variant onto a user-safe
/// [`crate::embedding::EmbeddingError`]; raw model/backend text never enters here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoolError {
    /// A buffer length disagreed with the declared `[batch, seq, hidden]` shape.
    ShapeMismatch { expected: usize, actual: usize },
    /// A shape dimension was zero (empty batch / seq / hidden).
    EmptyShape,
    /// An entire row was masked out (no real tokens) — mean pooling is undefined.
    ZeroMaskRow { row: usize },
    /// A produced value was `NaN`/`±∞`.
    NonFinite,
    /// A pooled row width disagreed with the expected embedding dimension.
    DimensionMismatch { expected: usize, actual: usize },
    /// The produced row count disagreed with the input batch count.
    CountMismatch { expected: usize, actual: usize },
}

/// Attention-mask-aware **mean pooling** over a `[batch, seq, hidden]` last-hidden
/// tensor, producing a `[batch, hidden]` buffer.
///
/// For each row, only tokens whose mask is non-zero contribute; the sum is
/// divided by the number of contributing tokens. A fully-masked row is a
/// [`PoolError::ZeroMaskRow`] (never a silent zero vector).
pub fn mean_pool(
    last_hidden: &[f32],
    attention_mask: &[i64],
    batch: usize,
    seq: usize,
    hidden: usize,
) -> Result<Vec<f32>, PoolError> {
    if batch == 0 || seq == 0 || hidden == 0 {
        return Err(PoolError::EmptyShape);
    }
    let expected_hidden = batch * seq * hidden;
    if last_hidden.len() != expected_hidden {
        return Err(PoolError::ShapeMismatch {
            expected: expected_hidden,
            actual: last_hidden.len(),
        });
    }
    if attention_mask.len() != batch * seq {
        return Err(PoolError::ShapeMismatch {
            expected: batch * seq,
            actual: attention_mask.len(),
        });
    }

    let mut out = vec![0f32; batch * hidden];
    for b in 0..batch {
        let obase = b * hidden;
        let mut count = 0f32;
        for s in 0..seq {
            if attention_mask[b * seq + s] != 0 {
                count += 1.0;
                let base = (b * seq + s) * hidden;
                for h in 0..hidden {
                    out[obase + h] += last_hidden[base + h];
                }
            }
        }
        if count == 0.0 {
            return Err(PoolError::ZeroMaskRow { row: b });
        }
        for h in 0..hidden {
            out[obase + h] /= count;
        }
    }
    Ok(out)
}

/// **L2-normalize** each `[hidden]` row of a `[batch, hidden]` buffer in place.
///
/// A genuine zero vector (norm `0`) is left unchanged (documented behavior);
/// callers that require a non-degenerate vector detect it via finiteness/contract
/// checks upstream. A shape disagreement is a [`PoolError::ShapeMismatch`].
pub fn l2_normalize_rows(data: &mut [f32], batch: usize, hidden: usize) -> Result<(), PoolError> {
    if batch == 0 || hidden == 0 {
        return Err(PoolError::EmptyShape);
    }
    if data.len() != batch * hidden {
        return Err(PoolError::ShapeMismatch {
            expected: batch * hidden,
            actual: data.len(),
        });
    }
    for b in 0..batch {
        let base = b * hidden;
        let mut norm = 0f32;
        for h in 0..hidden {
            let v = data[base + h];
            norm += v * v;
        }
        let norm = norm.sqrt();
        if norm > 0.0 {
            for h in 0..hidden {
                data[base + h] /= norm;
            }
        }
    }
    Ok(())
}

/// Validate a pooled+normalized `[batch, hidden]` buffer against the contract:
/// finite values, `row_width == expected_dim`, and `batch == expected_batch`.
///
/// Returns the buffer split into one owned `Vec<f32>` per row on success.
pub fn split_validated_rows(
    data: &[f32],
    batch: usize,
    hidden: usize,
    expected_dim: usize,
    expected_batch: usize,
) -> Result<Vec<Vec<f32>>, PoolError> {
    if hidden != expected_dim {
        return Err(PoolError::DimensionMismatch {
            expected: expected_dim,
            actual: hidden,
        });
    }
    if batch != expected_batch {
        return Err(PoolError::CountMismatch {
            expected: expected_batch,
            actual: batch,
        });
    }
    if batch == 0 || hidden == 0 {
        return Err(PoolError::EmptyShape);
    }
    if data.len() != batch * hidden {
        return Err(PoolError::ShapeMismatch {
            expected: batch * hidden,
            actual: data.len(),
        });
    }
    if data.iter().any(|v| !v.is_finite()) {
        return Err(PoolError::NonFinite);
    }
    let mut rows = Vec::with_capacity(batch);
    for b in 0..batch {
        let base = b * hidden;
        rows.push(data[base..base + hidden].to_vec());
    }
    Ok(rows)
}

/// Take the first token's hidden state of every row (CLS pooling).
///
/// Sentence-transformer exports whose `1_Pooling/config.json` sets
/// `pooling_mode_cls_token: true` (notably `BAAI/bge-small-zh-v1.5`) reduce to
/// position 0, not to the attention-masked mean. Using mean pooling on such an
/// export yields wrong-but-plausible vectors: no error, just degraded recall.
pub fn cls_pool(
    last_hidden: &[f32],
    batch: usize,
    seq: usize,
    hidden: usize,
) -> Result<Vec<f32>, PoolError> {
    if batch == 0 || seq == 0 || hidden == 0 {
        return Err(PoolError::EmptyShape);
    }
    if last_hidden.len() != batch * seq * hidden {
        return Err(PoolError::ShapeMismatch {
            expected: batch * seq * hidden,
            actual: last_hidden.len(),
        });
    }
    if last_hidden.iter().any(|v| !v.is_finite()) {
        return Err(PoolError::NonFinite);
    }
    // Same flat layout as `mean_pool`: batch rows of `hidden` values.
    let mut flat = Vec::with_capacity(batch * hidden);
    for b in 0..batch {
        let base = b * seq * hidden;
        flat.extend_from_slice(&last_hidden[base..base + hidden]);
    }
    Ok(flat)
}

/// Pool → L2-normalize → validate → split into per-row vectors.
///
/// The pooling strategy comes from the model's embedding metadata: e5 uses mean,
/// bge uses CLS. `output_dim` is the hidden size discovered from the real model
/// output (never a hardcoded assumption).
pub fn pool_normalize_validate_with(
    strategy: crate::embedding::metadata::Pooling,
    last_hidden: &[f32],
    attention_mask: &[i64],
    batch: usize,
    seq: usize,
    hidden: usize,
    expected_dim: usize,
) -> Result<Vec<Vec<f32>>, PoolError> {
    let mut pooled = match strategy {
        crate::embedding::metadata::Pooling::Mean => {
            mean_pool(last_hidden, attention_mask, batch, seq, hidden)?
        }
        crate::embedding::metadata::Pooling::Cls => cls_pool(last_hidden, batch, seq, hidden)?,
        // No exported model in this workspace uses last-token pooling; refusing
        // is safer than silently substituting a different reduction.
        crate::embedding::metadata::Pooling::LastToken => return Err(PoolError::EmptyShape),
    };
    l2_normalize_rows(&mut pooled, batch, hidden)?;
    split_validated_rows(&pooled, batch, hidden, expected_dim, batch)
}

/// Backward-compatible mean-pool entry point (e5's contract).
pub fn pool_normalize_validate(
    last_hidden: &[f32],
    attention_mask: &[i64],
    batch: usize,
    seq: usize,
    hidden: usize,
    expected_dim: usize,
) -> Result<Vec<Vec<f32>>, PoolError> {
    pool_normalize_validate_with(
        crate::embedding::metadata::Pooling::Mean,
        last_hidden,
        attention_mask,
        batch,
        seq,
        hidden,
        expected_dim,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cls_pool_takes_position_zero_not_the_masked_mean() {
        // Two tokens, two hidden dims. CLS is (1, 2); mean is (2.5, 4) —
        // deliberately NOT collinear, so the two reductions differ even after
        // L2 normalization. (1,2) vs (2,4) would be collinear and normalize to
        // the same unit vector, making this test vacuous.
        let hidden = vec![1.0, 2.0, 4.0, 6.0];
        let mask = vec![1, 1];
        let cls = cls_pool(&hidden, 1, 2, 2).unwrap();
        assert_eq!(cls, vec![1.0, 2.0]);

        let via_strategy = pool_normalize_validate_with(
            crate::embedding::metadata::Pooling::Cls,
            &hidden,
            &mask,
            1,
            2,
            2,
            2,
        )
        .unwrap();
        let via_mean = pool_normalize_validate(&hidden, &mask, 1, 2, 2, 2).unwrap();
        // Different directions after L2: proves the strategy actually drives
        // the reduction rather than being metadata decoration.
        assert_ne!(via_strategy[0], via_mean[0]);
    }

    fn l2(v: &[f32]) -> f32 {
        v.iter().map(|x| x * x).sum::<f32>().sqrt()
    }

    #[test]
    fn mean_pool_averages_unmasked_tokens() {
        // batch=1, seq=2, hidden=2; both tokens real.
        let hidden = vec![1.0f32, 3.0, 3.0, 5.0];
        let mask = vec![1i64, 1];
        let out = mean_pool(&hidden, &mask, 1, 2, 2).unwrap();
        assert_eq!(out, vec![2.0, 4.0]);
    }

    #[test]
    fn mean_pool_ignores_padding() {
        // Second token is padding; only the first contributes.
        let hidden = vec![1.0f32, 3.0, 100.0, 100.0];
        let mask = vec![1i64, 0];
        let out = mean_pool(&hidden, &mask, 1, 2, 2).unwrap();
        assert_eq!(out, vec![1.0, 3.0]);
    }

    #[test]
    fn mean_pool_is_batch_size_invariant() {
        // The same row pooled alone vs inside a larger batch must match exactly.
        let row = vec![1.0f32, 3.0, 3.0, 5.0];
        let mask_row = vec![1i64, 1];
        let alone = mean_pool(&row, &mask_row, 1, 2, 2).unwrap();

        let mut batched = row.clone();
        batched.extend_from_slice(&[9.0, 9.0, 9.0, 9.0]); // a distractor row
        let mask_batched = vec![1i64, 1, 1, 0];
        let out = mean_pool(&batched, &mask_batched, 2, 2, 2).unwrap();
        assert_eq!(&out[0..2], &alone[..]);
    }

    #[test]
    fn zero_mask_row_is_an_error() {
        let hidden = vec![1.0f32, 2.0];
        let mask = vec![0i64];
        assert_eq!(
            mean_pool(&hidden, &mask, 1, 1, 2),
            Err(PoolError::ZeroMaskRow { row: 0 })
        );
    }

    #[test]
    fn shape_mismatch_is_rejected() {
        let hidden = vec![1.0f32, 2.0, 3.0];
        let mask = vec![1i64];
        assert!(matches!(
            mean_pool(&hidden, &mask, 1, 1, 2),
            Err(PoolError::ShapeMismatch { .. })
        ));
    }

    #[test]
    fn l2_normalize_yields_unit_rows() {
        let mut data = vec![3.0f32, 4.0, 0.0, 5.0];
        l2_normalize_rows(&mut data, 2, 2).unwrap();
        assert!((l2(&data[0..2]) - 1.0).abs() < 1e-6);
        assert!((l2(&data[2..4]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn l2_normalize_leaves_zero_vector_untouched() {
        let mut data = vec![0.0f32, 0.0];
        l2_normalize_rows(&mut data, 1, 2).unwrap();
        assert_eq!(data, vec![0.0, 0.0]);
    }

    #[test]
    fn split_validated_rejects_wrong_dimension() {
        let data = vec![1.0f32, 0.0];
        assert_eq!(
            split_validated_rows(&data, 1, 2, 3, 1),
            Err(PoolError::DimensionMismatch {
                expected: 3,
                actual: 2
            })
        );
    }

    #[test]
    fn split_validated_rejects_non_finite() {
        let data = vec![1.0f32, f32::NAN];
        assert_eq!(
            split_validated_rows(&data, 1, 2, 2, 1),
            Err(PoolError::NonFinite)
        );
    }

    #[test]
    fn pool_normalize_validate_end_to_end() {
        // batch=2, seq=2, hidden=2.
        let hidden = vec![
            1.0f32, 0.0, 1.0, 0.0, // row 0 tokens -> mean (1,0)
            0.0, 2.0, 0.0, 4.0, // row 1 tokens -> mean (0,3)
        ];
        let mask = vec![1i64, 1, 1, 1];
        let rows = pool_normalize_validate(&hidden, &mask, 2, 2, 2, 2).unwrap();
        assert_eq!(rows.len(), 2);
        assert!((l2(&rows[0]) - 1.0).abs() < 1e-6);
        assert!((l2(&rows[1]) - 1.0).abs() < 1e-6);
        assert!((rows[0][0] - 1.0).abs() < 1e-6); // normalized (1,0)
        assert!((rows[1][1] - 1.0).abs() < 1e-6); // normalized (0,1)
    }
}
