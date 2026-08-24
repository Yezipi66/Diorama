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

/// O-3 fingerprint continuity guard: the fingerprint the real backend *emits*
/// must equal a fingerprint recomputed here from the model directory.
///
/// # Why this test has to exist
///
/// `contract_v2_identity.rs` mutates hand-built asset tuples, so it proves the
/// hashing primitive is order- and content-sensitive -- but it never touches
/// `OnnxE5SmallBackend`. Until this test, nothing in the workspace asserted
/// anything about the fingerprint a *real* backend puts on its vectors, so the
/// loader's asset manifest could drift silently and every gate would stay green.
///
/// # Why it is not a tautology
///
/// The manifest below is a deliberate second literal list. It does NOT call
/// into `identity_assets` (which is private anyway). If the loader's manifest
/// gains, loses, renames or reorders an entry, the two fingerprints diverge and
/// this test goes red. That is the entire point: two independent statements of
/// the same rule, cross-checked. Keeping it green after an intentional manifest
/// change means editing this list too -- deliberately, not accidentally.
#[test]
fn real_backend_fingerprint_matches_independent_recomputation() {
    #[cfg(not(feature = "semantic-onnx"))]
    {
        println!(
            "FPGUARD-SKIP: crate built without `semantic-onnx`; \
             no real backend exists to fingerprint."
        );
    }

    #[cfg(feature = "semantic-onnx")]
    {
        use haremcore_retrieval::embedding::real::{
            OnnxE5SmallBackend, E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV,
        };
        use haremcore_retrieval::{EmbeddingAdapter, VerifiedModelAssets};
        use std::path::PathBuf;

        let dir = match std::env::var(E5_SMALL_MODEL_ENV) {
            Ok(d) => PathBuf::from(d),
            Err(_) => {
                println!(
                    "FPGUARD-SKIP: require both {} and {}.",
                    E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV
                );
                return;
            }
        };
        if std::env::var(ONNXRUNTIME_DYLIB_ENV).is_err() {
            println!(
                "FPGUARD-SKIP: require both {} and {}.",
                E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV
            );
            return;
        }

        // Independent manifest. Mandatory: model.onnx, tokenizer.json.
        // Optional-iff-present: config.json.
        let model_path = dir.join("model.onnx");
        let tokenizer_path = dir.join("tokenizer.json");
        let config_path = dir.join("config.json");
        assert!(
            model_path.exists(),
            "FPGUARD: model.onnx missing under the configured model directory"
        );
        assert!(
            tokenizer_path.exists(),
            "FPGUARD: tokenizer.json missing under the configured model directory"
        );
        let mut assets: Vec<(String, PathBuf)> = vec![
            ("model.onnx".to_string(), model_path),
            ("tokenizer.json".to_string(), tokenizer_path),
        ];
        let config_present = config_path.exists();
        if config_present {
            assets.push(("config.json".to_string(), config_path));
        }
        let expected = VerifiedModelAssets::from_files(&assets)
            .expect("FPGUARD: independent fingerprint recomputation failed")
            .fingerprint()
            .0
            .clone();

        let backend = OnnxE5SmallBackend::shared_from_env()
            .expect("FPGUARD: model dir configured but the singleton failed to load");
        let emitted = backend.metadata().artifact_fingerprint.0.clone();

        // Emitted unconditionally so the evidence file records both sides even
        // on a pass; a bare `ok` would not tell a later reader what was hashed.
        println!(
            "FPGUARD assets={} config_json={} expected={} emitted={}",
            assets.len(),
            config_present,
            expected,
            emitted
        );
        assert_eq!(
            emitted, expected,
            "FPGUARD: the backend's emitted artifact fingerprint disagrees with an \
             independent recomputation over the same directory -- the loader's asset \
             manifest and this test's manifest have drifted apart"
        );
    }
}
