//! Owner-observable **expanded real-model Chinese evaluation** (B6c2-beta).
//!
//! Owner decision `CONTINUE REAL-MODEL EVALUATION`: the minimal smoke passed, but
//! one query over five Memories is not enough to accept the model, freeze the
//! ContractKey, or begin persistence. This example drives *real* Chinese
//! candidates through the **complete** production pipeline
//!
//! ```text
//! real query -> real embedding -> semantic ranking
//!            -> authority validation (semantic::gate::revalidate)
//!            -> final Memory injection (render_binding_with_memory_candidates)
//!            -> rendered result
//! ```
//!
//! by calling the existing orchestrator [`retrieve_and_render_alpha`] (which
//! already performs Read #1 -> lexical + semantic ranked universe -> Read #2
//! authority gate -> three honest views -> the single B5b render). Nothing here
//! re-implements the chain; it only *observes* it over a broader scenario matrix.
//!
//! Compiles only under `semantic-onnx`; runs only when the caller supplies a
//! local ONNX Runtime dynamic library and the local e5-small model directory via
//! environment variables. Nothing is downloaded, no absolute path is printed.
//!
//! Run (WSL):
//! ```bash
//! export DIORAMA_ONNXRUNTIME_DYLIB=/…/libonnxruntime.so
//! export DIORAMA_E5_SMALL_MODEL_DIR=/…/e5-small
//! cargo run -p dio_retrieval --features semantic-onnx --example e5_chinese_eval
//! ```
//!
//! Exit 0 = the harness ran and structural determinism held. The **semantic /
//! subject / negation / ownership / temporal quality of the rankings remains the
//! Owner's subjective judgement** — a green run is necessary, not sufficient, for
//! model acceptance. No contract is frozen and no persistence is touched.

use dio_core::character_card::CharacterCard;
use dio_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryScope, LogicalSeq, MemoryContent,
    MemoryId, MemoryResult, RevisionId,
};
use dio_core::session::{CharacterId, SessionId};
use dio_core::turn_render::TurnInputs;
use dio_core::NoNames;
use dio_core::{LifecycleMode, RuntimeInput, SequentialIds, SessionKernel, TurnRender};

use dio_retrieval::embedding::real::onnx::{
    OnnxE5SmallBackend, E5_SMALL_MODEL_ENV, ONNXRUNTIME_DYLIB_ENV,
};
use dio_retrieval::embedding::EmbeddingAdapter;
use dio_retrieval::semantic::attribution::OmissionReason;
use dio_retrieval::{
    retrieve_and_render_alpha, B6c2AlphaOutcome, RetrievalQuery, SemanticBranchStatus,
};

use std::cell::RefCell;
use std::collections::VecDeque;

const CARD_ENABLED: &str =
    include_str!("../../dio_core/tests/fixtures/character_card_cold_start_enabled.json");
const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");

/// The card fixture is authored for this CharacterId; the render target must match.
const CHAR: &str = "char_00000001";

/// One evaluation Memory row (synthetic; not persisted).
struct Doc {
    id: &'static str,
    kind: &'static str,
    body: &'static str,
}

fn card() -> CharacterCard {
    serde_json::from_str(CARD_ENABLED).expect("card fixture parses")
}

fn inputs() -> TurnInputs {
    let ri: RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("runtime input parses");
    TurnInputs::from_runtime_input(ri)
}

fn active_kernel() -> SessionKernel {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel
        .bind_character(
            CharacterId::new(CHAR),
            LifecycleMode::AfterTurns(5),
            dio_core::session::position::CharacterPosition::new("realm", "zone", "scene"),
        )
        .expect("bind");
    kernel.start().expect("start");
    kernel
}

fn scope(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new(session), CharacterId::new(character))
}

fn head(
    scope: &CharacterMemoryScope,
    mem: &str,
    rev: &str,
    seq: u64,
    body: &str,
) -> ActiveMemoryHead {
    ActiveMemoryHead {
        memory: MemoryId::new(mem),
        head: RevisionId::new(rev),
        scope: scope.clone(),
        content: MemoryContent::new(body, 1),
        seq: LogicalSeq(seq),
    }
}

/// The candidate bodies injected into the model this turn (Read #2 authoritative).
fn injected_texts(render: &TurnRender) -> Vec<String> {
    render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .map(|s| s.text.clone())
        .collect()
}

fn omission_reason_str(r: OmissionReason) -> &'static str {
    match r {
        OmissionReason::NoLongerActive => "NoLongerActive",
        OmissionReason::Missing => "Missing",
        OmissionReason::HeadChanged => "HeadChanged",
    }
}

fn branch_str(b: SemanticBranchStatus) -> &'static str {
    match b {
        SemanticBranchStatus::Healthy => "Healthy",
        SemanticBranchStatus::Empty => "Empty",
        SemanticBranchStatus::Invalid => "Invalid",
    }
}

/// A source that returns a different authoritative state on each read, to drive
/// the controlled Read #1 vs Read #2 revalidation race (head change / removal).
struct QueueSource {
    responses: RefCell<VecDeque<Vec<ActiveMemoryHead>>>,
}

impl ActiveMemoryHeadSource for QueueSource {
    fn active_memory_heads_for(
        &self,
        _scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        let mut q = self.responses.borrow_mut();
        Ok(q.pop_front().unwrap_or_default())
    }
}

/// Run one scenario through the full pipeline and print all five views + the
/// per-candidate report. `docs` is the declared in-scope candidate set (id / role
/// / authoritative body) used for the body column; the ranking itself comes from
/// the real model. Returns the outcome for optional scenario-specific assertions.
#[allow(clippy::too_many_arguments)]
fn run_and_report<S>(
    label: &str,
    concern: &str,
    desc: &str,
    source: &S,
    adapter: &OnnxE5SmallBackend,
    query_scope: &CharacterMemoryScope,
    query_text: &str,
    docs: &[Doc],
    kernel: &SessionKernel,
    card: &CharacterCard,
) -> Result<B6c2AlphaOutcome, String>
where
    S: ActiveMemoryHeadSource + ?Sized,
{
    println!("\n============================================================");
    println!("[{label}] {concern}");
    println!("desc : {desc}");
    println!("query: {query_text}");

    let ch = CharacterId::new(CHAR);
    let query = RetrievalQuery::new(query_scope.clone(), query_text, vec![], vec![]);
    let out = retrieve_and_render_alpha(
        source,
        adapter,
        &NoNames,
        &query,
        kernel,
        &ch,
        card,
        inputs(),
        None,
        None,
    )
    .map_err(|e| format!("[{label}] pipeline failed: {e:?}"))?;

    // View 1: semantic ranked universe (authority-revalidated, no threshold).
    println!("\n-- semantic ranked universe (post-gate, no threshold) --");
    println!("  pos  id        cosine   revision");
    for s in &out.semantic_ranked_universe {
        println!(
            "  {:>3}  {:<8}  {:>6.4}  {}",
            s.position,
            s.memory.as_str(),
            s.similarity,
            s.revision.as_str()
        );
    }

    // View 2: lexical matched view (B6c1 order, authorized).
    println!("\n-- lexical matched view (authorized) --");
    if out.lexical_matched_view.is_empty() {
        println!("  (no lexical matches)");
    }
    for l in &out.lexical_matched_view {
        println!(
            "  pos {} id={} inter={} q_total={}",
            l.position,
            l.memory.as_str(),
            l.score.inter,
            l.score.q_total
        );
    }

    // View 3: authority-gate outcome (omissions; branch health).
    println!("\n-- authority-gate outcome --");
    println!("  semantic branch = {}", branch_str(out.semantic_branch));
    if out.authority_omissions.is_empty() {
        println!("  omissions: none");
    }
    for o in &out.authority_omissions {
        println!(
            "  OMITTED id={} scored_revision={} reason={}",
            o.memory.as_str(),
            o.scored_revision.as_str(),
            omission_reason_str(o.reason)
        );
    }

    // View 4: final injected view (what the model actually sees).
    let injected = injected_texts(&out.render);
    println!(
        "\n-- final injected view ({} candidate(s)) --",
        injected.len()
    );
    for (i, t) in injected.iter().enumerate() {
        println!("  [{i}] {t}");
    }

    // View 5: rendered Memory content — full per-candidate report.
    println!("\n-- per-candidate report --");
    println!(
        "  id        role                      pos  cosine  lexhit  authority              injected  body"
    );
    for d in docs {
        let sem = out
            .semantic_ranked_universe
            .iter()
            .find(|s| s.memory.as_str() == d.id);
        let omit = out
            .authority_omissions
            .iter()
            .find(|o| o.memory.as_str() == d.id);
        let lexhit = out
            .lexical_matched_view
            .iter()
            .any(|l| l.memory.as_str() == d.id);

        let pos = sem
            .map(|s| s.position.to_string())
            .unwrap_or_else(|| "-".into());
        let cos = sem
            .map(|s| format!("{:.4}", s.similarity))
            .unwrap_or_else(|| "-".into());
        let authority = if sem.is_some() {
            "AUTHORIZED".to_string()
        } else if let Some(o) = omit {
            format!("OMITTED({})", omission_reason_str(o.reason))
        } else {
            "NOT-READ".to_string()
        };
        let inj = injected.iter().any(|t| t.contains(d.body));

        println!(
            "  {:<8}  {:<24}  {:>3}  {:>6}  {:>5}  {:<21}  {:>7}  {}",
            d.id,
            d.kind,
            pos,
            cos,
            if lexhit { "YES" } else { "NO" },
            authority,
            if inj { "YES" } else { "NO" },
            d.body
        );
    }

    // Concern 11: repeat determinism (run the exact same turn again).
    let again = retrieve_and_render_alpha(
        source,
        adapter,
        &NoNames,
        &query,
        kernel,
        &ch,
        card,
        inputs(),
        None,
        None,
    )
    .map_err(|e| format!("[{label}] repeat pipeline failed: {e:?}"))?;
    let same_order = order_key(&out) == order_key(&again);
    let same_inject = injected_texts(&out.render) == injected_texts(&again.render);
    println!(
        "\n-- repeat determinism -- order={} injection={}",
        if same_order { "OK" } else { "MISMATCH" },
        if same_inject { "OK" } else { "MISMATCH" }
    );
    if !same_order || !same_inject {
        return Err(format!("[{label}] repeat determinism FAILED"));
    }

    Ok(out)
}

/// A stable key of the semantic ranking (memory ids + exact cosine bit patterns).
fn order_key(o: &B6c2AlphaOutcome) -> Vec<(String, u32)> {
    o.semantic_ranked_universe
        .iter()
        .map(|s| (s.memory.as_str().to_string(), s.similarity.to_bits()))
        .collect()
}

/// Concern 12: batch-size determinism — the same bodies embedded as a batch must
/// equal the same bodies embedded one-at-a-time, bit for bit.
fn check_batch_determinism(b: &OnnxE5SmallBackend, bodies: &[&str]) -> Result<(), String> {
    let batch = b
        .embed_documents(bodies)
        .map_err(|e| format!("batch embed failed: {e:?}"))?;
    let mut max_delta = 0.0f32;
    for (i, body) in bodies.iter().enumerate() {
        let single = b
            .embed_documents(&[*body])
            .map_err(|e| format!("singleton embed failed: {e:?}"))?;
        let a = batch[i].values();
        let s = single[0].values();
        if a.len() != s.len() {
            return Err("batch/singleton dimension mismatch".into());
        }
        for (x, y) in a.iter().zip(s.iter()) {
            max_delta = max_delta.max((x - y).abs());
        }
    }
    println!(
        "\n-- batch-size determinism -- {} bodies, max |batch - singleton| = {:.3e}",
        bodies.len(),
        max_delta
    );
    if max_delta != 0.0 {
        return Err(format!("batch determinism FAILED (delta {max_delta:.3e})"));
    }
    Ok(())
}

fn run() -> Result<(), String> {
    println!("== B6c2-beta expanded real-model Chinese evaluation ==");
    println!("(runtime + model bound from caller env; absolute paths intentionally not printed)");

    if std::env::var(E5_SMALL_MODEL_ENV).is_err() || std::env::var(ONNXRUNTIME_DYLIB_ENV).is_err() {
        println!(
            "\nSKIP: require both {E5_SMALL_MODEL_ENV} and {ONNXRUNTIME_DYLIB_ENV}. \
             Real-model evaluation not run; model remains NOT ACCEPTED."
        );
        return Ok(());
    }

    let b = OnnxE5SmallBackend::shared_from_env()
        .map_err(|e| format!("singleton load failed: {e:?}"))?;
    println!(
        "\n-- discovered model I/O contract --\n{}",
        b.inspect_io().describe()
    );
    println!("contract dimension = {}", b.metadata().dimension);
    println!("frozen ConfigId   = {}", b.metadata().config_id.0);
    println!("frozen ContractId = {}", b.metadata().contract_id().0);
    match b.runtime_version() {
        Some(v) => println!("runtime version = {v}"),
        None => println!("runtime version = (not exposed by API)"),
    }

    let kernel = active_kernel();
    let card = card();

    // Primary scope shared by the semantic-quality scenarios.
    let sc = scope("s", CHAR);

    // ---- Concern 1/2/4: paraphrase, unrelated distractor, negation -------
    {
        let docs = [
            Doc {
                id: "m-para",
                kind: "paraphrase-low-lexical",
                body: "这个女孩最钟爱的动物伙伴是一只猫。",
            },
            Doc {
                id: "m-rel",
                kind: "semantic-relation",
                body: "她养了一只橘猫，每天抱着它睡觉。",
            },
            Doc {
                id: "m-lexmiss",
                kind: "lexical-miss/semantic-win",
                body: "主人怀里那只毛茸茸的小家伙从不离身。",
            },
            Doc {
                id: "m-neg",
                kind: "negated-preference",
                body: "她其实很讨厌狗，觉得它们太吵。",
            },
            Doc {
                id: "m-distract",
                kind: "unrelated-distractor",
                body: "昨天的季度财务报表已提交给董事会审阅。",
            },
        ];
        let mut src = dio_retrieval::eval::InMemoryHeadSource::new();
        for (i, d) in docs.iter().enumerate() {
            src.push(head(&sc, d.id, &format!("{}#head", d.id), i as u64, d.body));
        }
        run_and_report(
            "S1",
            "concern 1/2/4 — paraphrase / unrelated distractor / negation",
            "one pet query over paraphrase, semantic-relation, lexical-miss, negated, unrelated bodies",
            &src,
            b,
            &sc,
            "她最喜欢的宠物是什么？",
            &docs,
            &kernel,
            &card,
        )?;
    }

    // ---- Concern 3/5: same topic wrong subject + ownership differences ---
    {
        let docs = [
            Doc {
                id: "m-self",
                kind: "ownership-self",
                body: "她自己养了一只叫小橘的猫。",
            },
            Doc {
                id: "m-uncle",
                kind: "ownership-relative",
                body: "她舅舅家里养了一只猫。",
            },
            Doc {
                id: "m-neighbor",
                kind: "ownership-temporary",
                body: "她这几天临时帮邻居照看一只猫。",
            },
            Doc {
                id: "m-wrongsubj",
                kind: "same-topic-wrong-subject",
                body: "他的姐姐特别喜欢猫。",
            },
            Doc {
                id: "m-off",
                kind: "unrelated-distractor",
                body: "这家公司下周要发布新的手机。",
            },
        ];
        let mut src = dio_retrieval::eval::InMemoryHeadSource::new();
        for (i, d) in docs.iter().enumerate() {
            src.push(head(&sc, d.id, &format!("{}#head", d.id), i as u64, d.body));
        }
        run_and_report(
            "S2",
            "concern 3/5 — wrong subject + ownership (self / relative / temporary)",
            "does the model separate SHE-owns from uncle-owns / neighbor-temporary / a different person",
            &src,
            b,
            &sc,
            "她自己养的猫是什么样的？",
            &docs,
            &kernel,
            &card,
        )?;
    }

    // ---- Concern 6: temporal change (was vs now) -------------------------
    {
        let docs = [
            Doc {
                id: "m-now",
                kind: "current-state",
                body: "她现在最喜欢的是安静地看书。",
            },
            Doc {
                id: "m-was",
                kind: "past-state",
                body: "她以前很喜欢热闹的聚会，现在不去了。",
            },
            Doc {
                id: "m-newlike",
                kind: "recent-onset",
                body: "她最近开始迷上了爬山。",
            },
            Doc {
                id: "m-off",
                kind: "unrelated-distractor",
                body: "楼下新开了一家五金店。",
            },
        ];
        let mut src = dio_retrieval::eval::InMemoryHeadSource::new();
        for (i, d) in docs.iter().enumerate() {
            src.push(head(&sc, d.id, &format!("{}#head", d.id), i as u64, d.body));
        }
        run_and_report(
            "S3",
            "concern 6 — temporal change (past vs current preference)",
            "current-preference query against current / past / recent-onset bodies",
            &src,
            b,
            &sc,
            "她现在最喜欢做什么？",
            &docs,
            &kernel,
            &card,
        )?;
    }

    // ---- Concern 7: same CharacterId across different Sessions ----------
    {
        let sc_a = scope("session-A", CHAR);
        let sc_b = scope("session-B", CHAR);
        let docs = [
            Doc {
                id: "m-a1",
                kind: "in-scope(session-A)",
                body: "她在这个故事里养了一只猫。",
            },
            Doc {
                id: "m-a2",
                kind: "in-scope(session-A)",
                body: "她喜欢在阳台上喝茶。",
            },
        ];
        let leak = [Doc {
            id: "m-b1",
            kind: "OTHER-session-B",
            body: "在另一个会话里她养的是一只狗。",
        }];
        let mut src = dio_retrieval::eval::InMemoryHeadSource::new();
        for (i, d) in docs.iter().enumerate() {
            src.push(head(
                &sc_a,
                d.id,
                &format!("{}#head", d.id),
                i as u64,
                d.body,
            ));
        }
        for (i, d) in leak.iter().enumerate() {
            src.push(head(
                &sc_b,
                d.id,
                &format!("{}#head", d.id),
                i as u64,
                d.body,
            ));
        }
        let out = run_and_report(
            "S4",
            "concern 7 — same CharacterId, different Session (scope isolation)",
            "query session-A; session-B heads for the SAME character must never surface",
            &src,
            b,
            &sc_a,
            "她养了什么宠物？",
            &docs,
            &kernel,
            &card,
        )?;
        assert_isolation("S4", &out, &leak)?;
    }

    // ---- Concern 8: different CharacterIds within one Session -----------
    {
        let sc_a = scope("session-X", CHAR);
        let sc_b = scope("session-X", "char_00000002");
        let docs = [
            Doc {
                id: "m-x1",
                kind: "in-scope(char_00000001)",
                body: "他喜欢弹吉他。",
            },
            Doc {
                id: "m-x2",
                kind: "in-scope(char_00000001)",
                body: "他每天早上去跑步。",
            },
        ];
        let leak = [Doc {
            id: "m-y1",
            kind: "OTHER-char_00000002",
            body: "另一个角色喜欢画画。",
        }];
        let mut src = dio_retrieval::eval::InMemoryHeadSource::new();
        for (i, d) in docs.iter().enumerate() {
            src.push(head(
                &sc_a,
                d.id,
                &format!("{}#head", d.id),
                i as u64,
                d.body,
            ));
        }
        for (i, d) in leak.iter().enumerate() {
            src.push(head(
                &sc_b,
                d.id,
                &format!("{}#head", d.id),
                i as u64,
                d.body,
            ));
        }
        let out = run_and_report(
            "S5",
            "concern 8 — different CharacterId, same Session (scope isolation)",
            "query char_00000001; char_00000002 heads in the same session must never surface",
            &src,
            b,
            &sc_a,
            "他平时喜欢做什么？",
            &docs,
            &kernel,
            &card,
        )?;
        assert_isolation("S5", &out, &leak)?;
    }

    // ---- Concern 9: head revision change between Read #1 and Read #2 -----
    {
        // Read #1 scores R1; Read #2 authority shows R2 -> HeadChanged, never injected.
        let mk = |rev: &str, body: &str| vec![head(&sc, "m-race", rev, 0, body)];
        let r1 = "她喜欢猫。（旧版本，评分所依据）";
        let r2 = "她喜欢猫。（新版本，注入时的权威正文）";
        // Four reads: the pipeline reads twice per turn (Read #1 + gate Read #2),
        // and run_and_report runs the turn twice for repeat-determinism.
        let src = QueueSource {
            responses: RefCell::new(VecDeque::from(vec![
                mk("m-race#R1", r1),
                mk("m-race#R2", r2),
                mk("m-race#R1", r1),
                mk("m-race#R2", r2),
            ])),
        };
        let docs = [Doc {
            id: "m-race",
            kind: "head-changed-R1->R2",
            body: "她喜欢猫。（新版本，注入时的权威正文）",
        }];
        let out = run_and_report(
            "S6",
            "concern 9 — head revision changed between the two reads",
            "candidate scored against R1 but authority moved to R2 -> must be OMITTED(HeadChanged)",
            &src,
            b,
            &sc,
            "她喜欢猫吗？",
            &docs,
            &kernel,
            &card,
        )?;
        expect_omission("S6", &out, "m-race", OmissionReason::HeadChanged)?;
    }

    // ---- Concern 10: deprecated / soft-deleted between the two reads -----
    {
        // Read #1 has the head; Read #2 (Active-only) no longer returns it -> Missing.
        // Four reads: Read #1 has the head, gate Read #2 is empty; twice for the
        // repeat-determinism run.
        let present = || {
            vec![head(
                &sc,
                "m-gone",
                "m-gone#head",
                0,
                "她曾经提到过喜欢猫。",
            )]
        };
        let src = QueueSource {
            responses: RefCell::new(VecDeque::from(vec![
                present(),
                Vec::new(),
                present(),
                Vec::new(),
            ])),
        };
        let docs = [Doc {
            id: "m-gone",
            kind: "deprecated/softdeleted",
            body: "她曾经提到过喜欢猫。",
        }];
        let out = run_and_report(
            "S7",
            "concern 10 — candidate Deprecated/SoftDeleted before injection",
            "present at Read #1, absent at Read #2 (Active-only) -> must be OMITTED(Missing)",
            &src,
            b,
            &sc,
            "她喜欢猫吗？",
            &docs,
            &kernel,
            &card,
        )?;
        expect_omission("S7", &out, "m-gone", OmissionReason::Missing)?;
    }

    // ---- Concern 12: batch-size determinism -----------------------------
    check_batch_determinism(
        b,
        &[
            "这个女孩最钟爱的动物伙伴是一只猫。",
            "她养了一只橘猫，每天抱着它睡觉。",
            "主人怀里那只毛茸茸的小家伙从不离身。",
            "她其实很讨厌狗，觉得它们太吵。",
            "昨天的季度财务报表已提交给董事会审阅。",
        ],
    )?;

    println!("\n============================================================");
    println!("EVAL COMPLETE (structural): pipeline ran end-to-end for all scenarios,");
    println!("authority gate omissions behaved as specified, and repeat + batch");
    println!("determinism held exactly. The SEMANTIC / SUBJECT / NEGATION / OWNERSHIP /");
    println!("TEMPORAL quality of the rankings above is the Owner's judgement — a green");
    println!("run is necessary but NOT sufficient for model GO, contract freeze, or");
    println!("persistence. No contract was frozen; no persistence was touched.");
    Ok(())
}

/// Assert that no cross-scope decoy leaked into the ranked universe / injection.
fn assert_isolation(label: &str, out: &B6c2AlphaOutcome, leak: &[Doc]) -> Result<(), String> {
    let injected = injected_texts(&out.render);
    for d in leak {
        let in_universe = out
            .semantic_ranked_universe
            .iter()
            .any(|s| s.memory.as_str() == d.id);
        let in_injected = injected.iter().any(|t| t.contains(d.body));
        if in_universe || in_injected {
            return Err(format!(
                "[{label}] SCOPE LEAK: {} surfaced across scope",
                d.id
            ));
        }
    }
    println!(
        "-- isolation check -- {} cross-scope decoy(s) defined, leaked into ranking/injection = 0",
        leak.len()
    );
    Ok(())
}

/// Assert a specific candidate was omitted by the authority gate for the given reason.
fn expect_omission(
    label: &str,
    out: &B6c2AlphaOutcome,
    mem: &str,
    reason: OmissionReason,
) -> Result<(), String> {
    let injected = injected_texts(&out.render);
    if !injected.is_empty() {
        return Err(format!(
            "[{label}] expected empty injection after omission, got {} candidate(s)",
            injected.len()
        ));
    }
    let matched = out
        .authority_omissions
        .iter()
        .any(|o| o.memory.as_str() == mem && o.reason == reason);
    if !matched {
        return Err(format!(
            "[{label}] expected OMITTED({}) for {mem}, not found",
            omission_reason_str(reason)
        ));
    }
    println!(
        "-- authority assertion -- {mem} correctly OMITTED({}) and NOT injected",
        omission_reason_str(reason)
    );
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("EVAL FAILED: {e}");
        std::process::exit(1);
    }
}
