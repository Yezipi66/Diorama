//! Real-model evaluation harness (§7/§10, authorization C-1/C-3).
//!
//! Two layers, honestly separated:
//!
//! - **Stub structural run** — always runs; proves the eval runner/evidence
//!   wiring, NOT semantic quality (JI-8).
//! - **Real-model run** — gated by `semantic-onnx` + a caller-supplied model
//!   directory. When the model path is absent it prints an explicit SKIP notice
//!   and passes; a skipped real-model test can NEVER satisfy the α completion
//!   gate. The only valid proof that the model actually ran is an `EVIDENCE`
//!   line in the output: a green test with a `SKIP` line never dlopen'd the
//!   runtime at all. On 2026-08-21 such a run was observed on Debian (three
//!   fixtures, dim=384), but the process died with SIGSEGV during teardown, so
//!   a clean non-zero-free CI exit has not been produced yet.

use haremcore_retrieval::embedding::metadata::BackendKind;
use haremcore_retrieval::eval::{proposed_baseline, run_fixture};
use haremcore_retrieval::StubEmbeddingBackend;

#[test]
fn stub_eval_runs_proposed_baseline_structurally() {
    // Structural only: verifies the runner produces complete ranked universes and
    // well-formed evidence. It makes NO semantic-quality claim (stub backend).
    let stub = StubEmbeddingBackend::default();
    for fixture in proposed_baseline() {
        let ev = run_fixture(&stub, &fixture).expect("stub eval runs");
        assert_eq!(ev.backend_kind, BackendKind::Stub);
        // Every document is ranked (complete universe, no threshold).
        assert_eq!(ev.semantic_order.len(), fixture.docs.len());
        // Evidence records identity for later provenance.
        assert!(!ev.config_id.is_empty());
    }
}

/// The real-model evaluation entry point. Without the `semantic-onnx` feature it
/// is a compiled-in explicit SKIP; the real run lives in the `cfg` block below.
#[test]
fn real_model_eval_e5_small_or_skip() {
    #[cfg(not(feature = "semantic-onnx"))]
    {
        println!(
            "SKIP real-model eval: crate built without `semantic-onnx`. \
             α remains NEEDS REAL-MODEL VERIFICATION."
        );
    }

    #[cfg(feature = "semantic-onnx")]
    {
        use haremcore_retrieval::embedding::real::{
            OnnxE5SmallBackend, E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV,
        };
        // The real run is offline: it needs BOTH a caller-provided model directory
        // and a caller-provided local ONNX Runtime dynamic library. Missing either
        // is an explicit skip (no path printed), never a failure.
        let have_model = std::env::var(E5_SMALL_MODEL_ENV).is_ok();
        let have_runtime = std::env::var(ONNXRUNTIME_DYLIB_ENV).is_ok();
        match (have_model, have_runtime) {
            (true, true) => {
                let backend = OnnxE5SmallBackend::shared_from_env()
                    .expect("model dir configured but singleton failed to load");
                for fixture in proposed_baseline() {
                    let ev = run_fixture(backend, &fixture).expect("real-model eval runs");
                    // Record automatic ranking evidence; adequacy is Owner-judged (C-3).
                    println!(
                        "EVIDENCE fixture={} model={} dim={} sep={:?} sem_order={:?}",
                        ev.fixture,
                        ev.model_id,
                        ev.dimension,
                        ev.score_separation,
                        ev.semantic_order
                    );
                    // Absolute similarities and the lexical ordering, recorded
                    // alongside the separation. `score_separation` is a
                    // *difference*, so it cannot distinguish a 0.85/0.79 pair
                    // from a 0.32/0.27 pair; threshold work needs the raw
                    // values. A re-run costs a full model pass over every
                    // fixture, so everything the evidence can carry is emitted.
                    println!(
                        "EVIDENCE-SIM fixture={} pos={:?} dis={:?} lex_order={:?}",
                        ev.fixture,
                        ev.positive_positions,
                        ev.distractor_positions,
                        ev.lexical_order
                    );
                }
            }
            _ => {
                // No path printed; explicit skip notice only.
                println!(
                    "SKIP real-model eval: require both {} and {}. \
                     α remains NEEDS REAL-MODEL VERIFICATION.",
                    E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV
                );
            }
        }
    }
}
