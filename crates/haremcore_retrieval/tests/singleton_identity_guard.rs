//! Negative test for the ONNX backend singleton's identity guard.
//!
//! Lives in its own integration-test binary **on purpose**: it repoints
//! `HAREMCORE_E5_SMALL_MODEL_DIR` mid-process, which would race any sibling
//! test that reads the same variable. Cargo gives each `tests/*.rs` its own
//! process, so nothing here can perturb the baseline suite.

/// Repointing the environment at a *different* model after the singleton is
/// built must produce a typed error, never a silent hand-back of the first
/// model (which would tag vectors with the wrong frozen ContractId).
#[test]
fn shared_from_env_rejects_model_swap() {
    #[cfg(not(feature = "semantic-onnx"))]
    {
        println!("SKIP singleton identity guard: built without `semantic-onnx`.");
    }

    #[cfg(feature = "semantic-onnx")]
    {
        use haremcore_retrieval::embedding::real::{
            OnnxE5SmallBackend, E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV,
        };
        use haremcore_retrieval::EmbeddingAdapter;

        const ALT_ENV: &str = "HAREMCORE_GUARD_ALT_MODEL_DIR";

        let primary = match std::env::var(E5_SMALL_MODEL_ENV) {
            Ok(v) => v,
            Err(_) => {
                println!("SKIP singleton identity guard: {E5_SMALL_MODEL_ENV} unset.");
                return;
            }
        };
        if std::env::var(ONNXRUNTIME_DYLIB_ENV).is_err() {
            println!("SKIP singleton identity guard: {ONNXRUNTIME_DYLIB_ENV} unset.");
            return;
        }
        let alt = match std::env::var(ALT_ENV) {
            Ok(v) => v,
            Err(_) => {
                println!("SKIP singleton identity guard: {ALT_ENV} unset.");
                return;
            }
        };
        assert_ne!(primary, alt, "guard needs two distinct model directories");

        // Build the singleton against the primary model.
        match OnnxE5SmallBackend::shared_from_env() {
            Ok(b) => println!("GUARD-INIT ok dim={}", b.metadata().dimension),
            Err(e) => {
                println!("SKIP singleton identity guard: primary load failed: {e:?}");
                return;
            }
        }

        // Repoint at a different model: must be refused.
        std::env::set_var(E5_SMALL_MODEL_ENV, &alt);
        let swapped = OnnxE5SmallBackend::shared_from_env();
        std::env::set_var(E5_SMALL_MODEL_ENV, &primary);

        match swapped {
            Err(haremcore_retrieval::embedding::EmbeddingError::RuntimeInit(msg)) => {
                assert!(
                    msg.contains("identity mismatch"),
                    "expected an identity-mismatch error, got: {msg}"
                );
                println!("GUARD-REJECTED msg={msg}");
            }
            Err(other) => panic!("expected RuntimeInit identity mismatch, got {other:?}"),
            Ok(_) => panic!("singleton silently accepted a different model"),
        }

        // The original model must still be served after the rejection.
        let back = OnnxE5SmallBackend::shared_from_env()
            .expect("primary model must still resolve after a rejected swap");
        println!("GUARD-RECOVERED dim={}", back.metadata().dimension);
    }
}
