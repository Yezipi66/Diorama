//! Real-model latency probe: bge-small-zh vs e5-small (opt-in, offline).
//!
//! Runs only when both paths are supplied; otherwise it reports SKIP and
//! passes. This is a measurement, not a quality gate: it prints timings and
//! similarity evidence without asserting adequacy.
//!
//! Run with:
//!   DIORAMA_BGE_SMALL_ZH_MODEL_DIR=/abs/path/models/bge_small_zh_v15
//!   DIORAMA_E5_SMALL_MODEL_DIR=/abs/path/models/e5_multilingual_small
//!   DIORAMA_ONNXRUNTIME_DYLIB=/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.21.0
//!   cargo test -p dio_retrieval --features semantic-onnx --test bge_latency_probe -- --nocapture
//!
//! No assertions about quality — only observable timings and match evidence.

use dio_retrieval::embedding::real::{OnnxE5SmallBackend, BGE_SMALL_ZH_DIMENSION};
use dio_retrieval::embedding::EmbeddingAdapter;
use std::time::Instant;

#[test]
fn probe_bge_latency() {
    if std::env::var("DIORAMA_BGE_SMALL_ZH_MODEL_DIR").is_err()
        || std::env::var("DIORAMA_ONNXRUNTIME_DYLIB").is_err()
    {
        println!("SKIP: model dir / runtime dylib not configured");
        return;
    }

    let t0 = Instant::now();
    // Configured paths must actually produce a loaded backend. Silently
    // falling back would make this bench a green no-op — the exact failure
    // mode it exists to detect.
    let backend = OnnxE5SmallBackend::shared_bge_from_env()
        .expect("bge backend must load with configured paths");
    assert_eq!(
        BGE_SMALL_ZH_DIMENSION, 512,
        "probe's expected contract must be bge (512-dim CLS), not e5"
    );
    let _ = backend; // keep the loaded singleton alive for the timings below
    println!("PROBE load_ms={}", t0.elapsed().as_millis());

    let queries = [
        "苏晚的母亲耳背，跟她说话要提高声音",
        "旅人害怕打雷",
        "猫在换毛",
        "剑修最爱用的那把剑叫什么",
    ];

    // First call includes any lazy init inside the session.
    let t1 = Instant::now();
    let first = backend
        .embed_query(queries[0])
        .expect("first query must embed");
    println!(
        "PROBE first_query_ms={} dim={}",
        t1.elapsed().as_millis(),
        first.values().len()
    );

    let mut total = 0u128;
    for (i, q) in queries.iter().enumerate() {
        let t = Instant::now();
        let vec = backend.embed_query(q).expect("query must embed");
        let ms = t.elapsed().as_millis();
        total += ms;
        println!(
            "PROBE query{i}_ms={ms} dim={} norm={:.4}",
            vec.values().len(),
            vec.values().iter().map(|v| v * v).sum::<f32>().sqrt()
        );
    }
    println!("PROBE avg_query_ms={}", total / queries.len() as u128);

    let docs = [
        "苏晚母亲的耳朵不太好，声音小了听不见。",
        "旅人每逢雷雨都会心神不宁。",
        "那只猫最近掉毛厉害，沙发上到处都是。",
        "人间长安的夜市有卖糖葫芦。",
    ];
    let t2 = Instant::now();
    let doc_vecs = backend.embed_documents(&docs).expect("docs must embed");
    println!("PROBE docs_4_ms={}", t2.elapsed().as_millis());

    // Cosine (vectors are already L2-normalized).
    for (qi, q) in queries.iter().enumerate() {
        let qv = backend.embed_query(q).expect("query");
        let mut best = (0usize, -1.0f32);
        for (di, dv) in doc_vecs.iter().enumerate() {
            let dot: f32 = qv
                .values()
                .iter()
                .zip(dv.values().iter())
                .map(|(a, b)| a * b)
                .sum();
            if dot > best.1 {
                best = (di, dot);
            }
        }
        println!(
            "PROBE match q{qi} -> doc{} score={:.4} text={}",
            best.0, best.1, docs[best.0]
        );
    }
}

/// Same queries against e5-small, for a like-for-like latency comparison with
/// bge above. Opt-in through E5_SMALL_MODEL_ENV + ONNXRUNTIME_DYLIB_ENV.
#[test]
fn probe_e5_latency_for_comparison() {
    use dio_retrieval::embedding::real::E5_SMALL_MODEL_ENV;

    if std::env::var(E5_SMALL_MODEL_ENV).is_err()
        || std::env::var("DIORAMA_ONNXRUNTIME_DYLIB").is_err()
    {
        println!("SKIP e5: model dir / runtime dylib not configured");
        return;
    }

    let t0 = Instant::now();
    let backend =
        OnnxE5SmallBackend::shared_from_env().expect("e5 backend must load with configured paths");
    println!("PROBE-E5 load_ms={}", t0.elapsed().as_millis());

    let queries = [
        "苏晚的母亲耳背，跟她说话要提高声音",
        "旅人害怕打雷",
        "猫在换毛",
        "剑修最爱用的那把剑叫什么",
    ];
    let t1 = Instant::now();
    let first = backend.embed_query(queries[0]).expect("first e5 query");
    println!(
        "PROBE-E5 first_query_ms={} dim={}",
        t1.elapsed().as_millis(),
        first.values().len()
    );

    let mut total = 0u128;
    for (i, q) in queries.iter().enumerate() {
        let t = Instant::now();
        let vec = backend.embed_query(q).expect("e5 query");
        let ms = t.elapsed().as_millis();
        total += ms;
        println!("PROBE-E5 query{i}_ms={ms} dim={}", vec.values().len());
    }
    println!("PROBE-E5 avg_query_ms={}", total / queries.len() as u128);

    let docs = [
        "苏晚母亲的耳朵不太好，声音小了听不见。",
        "旅人每逢雷雨都会心神不宁。",
        "那只猫最近掉毛厉害，沙发上到处都是。",
        "人间长安的夜市有卖糖葫芦。",
    ];
    let t2 = Instant::now();
    let doc_vecs = backend.embed_documents(&docs).expect("e5 docs");
    println!("PROBE-E5 docs_4_ms={}", t2.elapsed().as_millis());

    for (qi, q) in queries.iter().enumerate() {
        let qv = backend.embed_query(q).expect("e5 query");
        let mut best = (0usize, -1.0f32);
        for (di, dv) in doc_vecs.iter().enumerate() {
            let dot: f32 = qv
                .values()
                .iter()
                .zip(dv.values().iter())
                .map(|(a, b)| a * b)
                .sum();
            if dot > best.1 {
                best = (di, dot);
            }
        }
        println!(
            "PROBE-E5 match q{qi} -> doc{} score={:.4} text={}",
            best.0, best.1, docs[best.0]
        );
    }
}
