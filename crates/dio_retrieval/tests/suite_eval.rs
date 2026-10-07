//! Owner-authored baseline suite evaluation (S2), driven from an external JSON
//! corpus rather than the in-crate [`proposed_baseline`] proposal.
//!
//! Two layers, honestly separated (same discipline as `evaluation_real.rs`):
//!
//! - **Stub structural run** — runs whenever the suite path is configured.
//!   It proves the *loader and the metric plumbing*, NOT semantic quality: the
//!   stub backend has no semantics, so every number it produces is meaningless
//!   as a model judgement. Its purpose is to clear runway bugs (id resolution,
//!   scope construction, empty-gold handling, order-constraint evaluation)
//!   without spending a real model pass.
//! - **Real-model run** — additionally gated by `semantic-onnx` plus a
//!   caller-supplied model directory and ONNX Runtime library.
//!
//! **This harness invents no threshold** (§5). It reports positions, absolute
//! similarities, separations and constraint outcomes; admitting or rejecting a
//! model is an Owner judgement (C-3). Consequently the assertions here are
//! strictly *structural* — there is deliberately no `assert!(recall >= x)`.
//!
//! ## Scope modelling — read before interpreting the numbers
//!
//! [`InMemoryHeadSource::from_fixture`] stamps **every** document with the
//! fixture's single scope, so one fixture is one scope by construction. This
//! harness therefore places the decoy-character corpus in the **same** scope as
//! the primary corpus, which makes the decoys *hard negatives for ranking*:
//! "D01 user works part-time at a bookstore" against "M01 user works night shift at a 24-hour convenience store" is a
//! near-miss with contradictory content, which is exactly the pressure a
//! retrieval model should fail on if it is weak.
//!
//! **It is NOT a cross-scope leakage test.** Cross-scope isolation is a source
//! level guarantee (JI-7) that never reaches the model at all, and it must not
//! be reported from these numbers.
//!
//! ## Configuration
//!
//! ```text
//! DIORAMA_EVAL_SUITE_JSON=/path/to/retrieval_baseline_suite.json
//! ```
//!
//! Absent => explicit SKIP, never a failure. The path is configuration, not
//! identity, and is never printed.

use std::collections::{BTreeMap, BTreeSet};

use dio_core::memory::MemoryId;
use dio_retrieval::embedding::metadata::BackendKind;
use dio_retrieval::embedding::EmbeddingAdapter;
use dio_retrieval::eval::{run_fixture, scope, EvalDoc, EvalFixture};
use dio_retrieval::StubEmbeddingBackend;

/// Caller-supplied path to the baseline suite corpus. Configuration, not
/// identity — never logged.
const SUITE_ENV: &str = "DIORAMA_EVAL_SUITE_JSON";

/// Ranks reported for recall/MRR. Reported at several depths because the
/// production top-k is not yet decided; picking one here would be inventing a
/// policy the suite is meant to inform.
const DEPTHS: &[usize] = &[1, 3, 5, 10];

// ---------------------------------------------------------------------------
// Suite model (parsed from `serde_json::Value`)
// ---------------------------------------------------------------------------

/// One ordering requirement: `before` must outrank `after`.
#[derive(Debug, Clone)]
struct OrderConstraint {
    before: String,
    after: String,
}

/// One probe (a query plus its expectations).
#[derive(Debug, Clone)]
struct Probe {
    set: String,
    id: String,
    query: String,
    gold: Vec<String>,
    /// Designed hard negatives. A subset of the non-gold universe; kept
    /// separately so the *designed* separation can be reported alongside the
    /// strict whole-universe one.
    forbidden: Vec<String>,
    order: Vec<OrderConstraint>,
    expect_empty: bool,
}

/// The whole corpus plus every probe.
#[derive(Debug, Clone)]
struct Suite {
    /// `(memory id, body)` for the primary corpus followed by the decoy corpus,
    /// in file order. One flat universe — see the module note on scoping.
    docs: Vec<(String, String)>,
    probes: Vec<Probe>,
}

impl Suite {
    fn doc_ids(&self) -> BTreeSet<String> {
        self.docs.iter().map(|(id, _)| id.clone()).collect()
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Read a required string field, failing with the JSON pointer that was missing
/// rather than a bare `Option::unwrap` panic.
fn req_str(v: &serde_json::Value, at: &str) -> String {
    v.as_str()
        .unwrap_or_else(|| panic!("suite: expected a string at {at}, found {v}"))
        .to_string()
}

fn req_array<'a>(v: &'a serde_json::Value, at: &str) -> &'a Vec<serde_json::Value> {
    v.as_array()
        .unwrap_or_else(|| panic!("suite: expected an array at {at}, found {v}"))
}

/// Collect `[{id, text, ..}]` from one corpus block.
fn parse_corpus(v: &serde_json::Value, at: &str, out: &mut Vec<(String, String)>) {
    for (i, m) in req_array(&v["memories"], &format!("{at}.memories"))
        .iter()
        .enumerate()
    {
        let id = req_str(&m["id"], &format!("{at}.memories[{i}].id"));
        let text = req_str(&m["text"], &format!("{at}.memories[{i}].text"));
        out.push((id, text));
    }
}

fn parse_suite(raw: &str) -> Suite {
    let v: serde_json::Value = serde_json::from_str(raw).expect("suite: file is not valid JSON");

    let mut docs = Vec::new();
    parse_corpus(&v["scopes"]["primary"], "scopes.primary", &mut docs);
    parse_corpus(&v["scopes"]["decoy"], "scopes.decoy", &mut docs);

    let mut probes = Vec::new();
    for (si, set) in req_array(&v["sets"], "sets").iter().enumerate() {
        let set_id = req_str(&set["id"], &format!("sets[{si}].id"));
        for (pi, p) in req_array(&set["probes"], &format!("sets[{si}].probes"))
            .iter()
            .enumerate()
        {
            let at = format!("sets[{si}].probes[{pi}]");
            let strings = |field: &str| -> Vec<String> {
                match p.get(field) {
                    // Absent is treated as empty: `gold: []` and a missing
                    // `gold` mean the same thing to a reader, and silently
                    // dropping a present-but-malformed field would be worse.
                    None | Some(serde_json::Value::Null) => Vec::new(),
                    Some(x) => req_array(x, &format!("{at}.{field}"))
                        .iter()
                        .enumerate()
                        .map(|(k, s)| req_str(s, &format!("{at}.{field}[{k}]")))
                        .collect(),
                }
            };
            let order = match p.get("order_constraints") {
                None | Some(serde_json::Value::Null) => Vec::new(),
                Some(x) => req_array(x, &format!("{at}.order_constraints"))
                    .iter()
                    .enumerate()
                    .map(|(k, c)| {
                        let at = format!("{at}.order_constraints[{k}]");
                        OrderConstraint {
                            before: req_str(&c["before"], &format!("{at}.before")),
                            after: req_str(&c["after"], &format!("{at}.after")),
                        }
                    })
                    .collect(),
            };
            probes.push(Probe {
                set: set_id.clone(),
                id: req_str(&p["id"], &format!("{at}.id")),
                query: req_str(&p["query"], &format!("{at}.query")),
                gold: strings("gold"),
                forbidden: strings("forbidden"),
                order,
                expect_empty: p["expect_empty"].as_bool().unwrap_or(false),
            });
        }
    }

    Suite { docs, probes }
}

// ---------------------------------------------------------------------------
// Fixture construction
// ---------------------------------------------------------------------------

/// Build the fixture for one probe.
///
/// `distractors` is set to **every non-gold document**, not just the designed
/// `forbidden` ones. That is deliberate and is what makes a single inference
/// pass yield three different things:
///
/// 1. `EvalEvidence::score_separation` becomes the **strict** separation
///    `min(gold) - max(everything else)`, which is the quantity threshold work
///    actually needs;
/// 2. `distractor_positions` then carries an absolute similarity for every
///    non-gold document, i.e. the full score distribution;
/// 3. the **designed** separation against `forbidden` is recovered afterwards
///    by filtering that same list — no second model pass.
///
/// For an `expect_empty` probe (`gold` empty) this is the only way to obtain any
/// similarity at all: with both lists empty the evidence would carry no scores,
/// and the false-trigger rate would be unmeasurable.
fn fixture_for(suite: &Suite, probe: &Probe) -> EvalFixture {
    let gold: BTreeSet<&str> = probe.gold.iter().map(String::as_str).collect();
    EvalFixture {
        name: format!("{}-{}", probe.set, probe.id),
        // One scope by construction; see the module note. The session/character
        // labels are evaluation-local and carry no production meaning.
        scope: scope("suite-eval", "char_0000010G"),
        docs: suite
            .docs
            .iter()
            .map(|(id, body)| EvalDoc {
                memory: MemoryId::new(id.clone()),
                body: body.clone(),
            })
            .collect(),
        query: probe.query.clone(),
        positives: probe.gold.iter().cloned().map(MemoryId::new).collect(),
        distractors: suite
            .docs
            .iter()
            .filter(|(id, _)| !gold.contains(id.as_str()))
            .map(|(id, _)| MemoryId::new(id.clone()))
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// Metrics (reported, never thresholded)
// ---------------------------------------------------------------------------

/// `|gold ∩ top-k| / |gold|`. `None` when the probe has no gold (an
/// `expect_empty` probe), where recall is undefined rather than zero.
fn recall_at(order: &[MemoryId], gold: &[String], k: usize) -> Option<f64> {
    if gold.is_empty() {
        return None;
    }
    let top: BTreeSet<&str> = order.iter().take(k).map(MemoryId::as_str).collect();
    let hit = gold.iter().filter(|g| top.contains(g.as_str())).count();
    Some(hit as f64 / gold.len() as f64)
}

/// Reciprocal rank of the first gold document within the top `k`, else `0.0`.
fn rr_at(order: &[MemoryId], gold: &[String], k: usize) -> Option<f64> {
    if gold.is_empty() {
        return None;
    }
    let g: BTreeSet<&str> = gold.iter().map(String::as_str).collect();
    for (i, m) in order.iter().take(k).enumerate() {
        if g.contains(m.as_str()) {
            return Some(1.0 / (i as f64 + 1.0));
        }
    }
    Some(0.0)
}

/// Format an `Option<f32>` similarity for the evidence line.
fn sim(s: Option<f32>) -> String {
    match s {
        Some(v) => format!("{v:.4}"),
        None => "NA".to_string(),
    }
}

fn opt(v: Option<f64>) -> String {
    match v {
        Some(x) => format!("{x:.3}"),
        None => "NA".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Runner
// ---------------------------------------------------------------------------

/// Run every probe through `adapter` and print evidence lines.
///
/// Returns `(probes_run, order_constraints_passed, order_constraints_total)` so
/// the caller can assert only on things that are true regardless of model
/// quality.
fn run_suite<A: EmbeddingAdapter + ?Sized>(
    adapter: &A,
    suite: &Suite,
    label: &str,
) -> (usize, usize, usize) {
    let meta = adapter.metadata();
    println!(
        "SUITE-BEGIN label={} backend={:?} model={} dim={} docs={} probes={}",
        label,
        meta.backend_kind,
        meta.model_id,
        meta.dimension,
        suite.docs.len(),
        suite.probes.len()
    );

    let mut order_pass = 0usize;
    let mut order_total = 0usize;
    // Counted inside the loop on purpose. Returning `suite.probes.len()` would
    // be tautological: the caller could then only ever re-assert the length it
    // already had, so a probe silently skipped by a future `continue` would
    // still look like a full run.
    let mut ran = 0usize;

    for probe in &suite.probes {
        let fixture = fixture_for(suite, probe);
        let ev = run_fixture(adapter, &fixture).expect("suite fixture evaluates");

        // Every document must appear in the ranked universe (no threshold, §5).
        assert_eq!(
            ev.semantic_order.len(),
            suite.docs.len(),
            "{}-{}: ranked universe is incomplete",
            probe.set,
            probe.id
        );

        // Absolute similarity for every document, gold and non-gold alike.
        let mut sims: BTreeMap<&str, (Option<u64>, Option<f32>)> = BTreeMap::new();
        for (m, pos, s) in ev.positive_positions.iter().chain(&ev.distractor_positions) {
            sims.insert(m.as_str(), (*pos, *s));
        }

        // Designed separation: min(gold) - max(forbidden). Recovered from the
        // same evidence, so it costs no extra inference.
        let min_gold = probe
            .gold
            .iter()
            .filter_map(|g| sims.get(g.as_str()).and_then(|(_, s)| *s))
            .fold(None, |a: Option<f32>, s| Some(a.map_or(s, |x| x.min(s))));
        let max_forbidden = probe
            .forbidden
            .iter()
            .filter_map(|f| sims.get(f.as_str()).and_then(|(_, s)| *s))
            .fold(None, |a: Option<f32>, s| Some(a.map_or(s, |x| x.max(s))));
        let sep_designed = match (min_gold, max_forbidden) {
            (Some(g), Some(f)) => Some(g - f),
            _ => None,
        };

        let top1 = ev.semantic_order.first();
        let top1_sim = top1.and_then(|m| sims.get(m.as_str()).and_then(|(_, s)| *s));

        println!(
            "SUITE-PROBE set={} id={} empty={} gold={:?} r@1={} r@3={} r@5={} r@10={} \
             mrr@5={} sep_strict={} sep_designed={} top1={:?} top1_sim={}",
            probe.set,
            probe.id,
            probe.expect_empty,
            probe.gold,
            opt(recall_at(&ev.semantic_order, &probe.gold, DEPTHS[0])),
            opt(recall_at(&ev.semantic_order, &probe.gold, DEPTHS[1])),
            opt(recall_at(&ev.semantic_order, &probe.gold, DEPTHS[2])),
            opt(recall_at(&ev.semantic_order, &probe.gold, DEPTHS[3])),
            opt(rr_at(&ev.semantic_order, &probe.gold, DEPTHS[2])),
            sim(ev.score_separation),
            sim(sep_designed),
            top1.map(MemoryId::as_str),
            sim(top1_sim),
        );

        // Full score distribution, in ranked order. Emitted because a re-run
        // costs a whole model pass over every document, so the evidence should
        // carry everything the threshold sweep could possibly want.
        let dist: Vec<String> = ev
            .semantic_order
            .iter()
            .map(|m| {
                let s = sims.get(m.as_str()).and_then(|(_, v)| *v);
                format!("{}:{}", m.as_str(), sim(s))
            })
            .collect();
        println!(
            "SUITE-SIM set={} id={} ranked=[{}]",
            probe.set,
            probe.id,
            dist.join(",")
        );

        // Lexical order for the same query, so the B6c1 baseline stays
        // comparable without a second run.
        println!(
            "SUITE-LEX set={} id={} lex_order={:?}",
            probe.set,
            probe.id,
            ev.lexical_order
                .iter()
                .map(MemoryId::as_str)
                .collect::<Vec<_>>()
        );

        // Ordering requirements, evaluated against the ranked universe.
        for c in &probe.order {
            let pb = ev
                .semantic_order
                .iter()
                .position(|m| m.as_str() == c.before);
            let pa = ev.semantic_order.iter().position(|m| m.as_str() == c.after);
            let ok = matches!((pb, pa), (Some(b), Some(a)) if b < a);
            order_total += 1;
            if ok {
                order_pass += 1;
            }
            println!(
                "SUITE-ORDER set={} id={} before={} after={} \
                 pos_before={:?} pos_after={:?} pass={}",
                probe.set, probe.id, c.before, c.after, pb, pa, ok
            );
        }

        ran += 1;
    }

    println!(
        "SUITE-END label={} probes={}/{} order_pass={}/{}",
        label,
        ran,
        suite.probes.len(),
        order_pass,
        order_total
    );
    (ran, order_pass, order_total)
}

/// Load the suite, or `None` when it is not configured.
fn load_suite() -> Option<Suite> {
    // The path is configuration, never identity: not printed, on any branch.
    let path = std::env::var(SUITE_ENV).ok()?;
    let raw = std::fs::read_to_string(path).expect("suite: configured path is not readable");
    let suite = parse_suite(&raw);

    // Runway checks — these catch corpus bugs before a model pass is spent.
    let ids = suite.doc_ids();
    assert_eq!(
        ids.len(),
        suite.docs.len(),
        "suite: duplicate memory ids in the corpus"
    );
    let mut probe_ids = BTreeSet::new();
    for p in &suite.probes {
        let key = format!("{}-{}", p.set, p.id);
        assert!(
            probe_ids.insert(key.clone()),
            "suite: duplicate probe {key}"
        );
        for g in &p.gold {
            assert!(
                ids.contains(g),
                "suite: probe {key} references unknown gold {g}"
            );
        }
        for f in &p.forbidden {
            assert!(
                ids.contains(f),
                "suite: probe {key} references unknown forbidden {f}"
            );
        }
        for c in &p.order {
            assert!(
                ids.contains(&c.before) && ids.contains(&c.after),
                "suite: probe {key} order constraint references an unknown memory"
            );
        }
        assert_eq!(
            p.expect_empty,
            p.gold.is_empty(),
            "suite: probe {key} disagrees with itself — expect_empty must mean no gold"
        );
    }
    Some(suite)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn suite_structural_run_with_stub_or_skip() {
    let Some(suite) = load_suite() else {
        println!("SKIP suite eval: require {SUITE_ENV}.");
        return;
    };

    // Structural only. The stub backend has no semantics, so the recall/MRR
    // numbers printed here are NOT a model judgement (JI-8) — they exist to
    // prove the loader, the metric plumbing and the constraint evaluation are
    // sound before a real model pass is spent on them.
    let stub = StubEmbeddingBackend::default();
    assert_eq!(stub.metadata().backend_kind, BackendKind::Stub);
    let (probes, _pass, total) = run_suite(&stub, &suite, "stub-structural");
    assert!(probes > 0, "suite: no probes were loaded");
    assert_eq!(
        probes,
        suite.probes.len(),
        "suite: {} probes loaded but only {} were evaluated",
        suite.probes.len(),
        probes
    );
    assert!(
        total > 0,
        "suite: no ordering constraints were evaluated — the corpus declares some, \
         so zero means the loader dropped them"
    );
}

#[test]
fn suite_real_model_run_or_skip() {
    #[cfg(not(feature = "semantic-onnx"))]
    {
        println!("SKIP suite real-model eval: crate built without `semantic-onnx`.");
    }

    #[cfg(feature = "semantic-onnx")]
    {
        use dio_retrieval::embedding::real::{
            OnnxE5SmallBackend, E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV,
        };

        let Some(suite) = load_suite() else {
            println!("SKIP suite real-model eval: require {SUITE_ENV}.");
            return;
        };
        let have_model = std::env::var(E5_SMALL_MODEL_ENV).is_ok();
        let have_runtime = std::env::var(ONNXRUNTIME_DYLIB_ENV).is_ok();
        if !(have_model && have_runtime) {
            println!(
                "SKIP suite real-model eval: require both {} and {}.",
                E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV
            );
            return;
        }

        let backend = OnnxE5SmallBackend::shared_from_env()
            .expect("model dir configured but backend failed to load");
        // `backend` is already `&'static OnnxE5SmallBackend`; `&*backend` would
        // reborrow a reference for nothing (clippy::borrow_deref_ref). It is a
        // leftover from when `from_env()` handed back an owned value.
        run_suite(backend, &suite, "e5-small-real");
    }
}
