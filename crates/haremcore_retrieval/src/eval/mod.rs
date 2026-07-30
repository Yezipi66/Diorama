//! Real-model evaluation tooling & evidence (B6c2-α §11, authorization C-3).
//!
//! Executor-owned: fixture schema, in-memory source, evaluation runner, and
//! evidence/report format, plus an **initial** fixture proposal
//! ([`proposed_baseline`]). Per C-3 the semantic examples here are a *proposal* —
//! model adequacy is a human Owner judgement, and a green test alone never proves
//! semantic quality.
//!
//! The runner records **automatic** ranking evidence only (positions, scores,
//! separation, lexical-vs-semantic order, determinism); it **invents no
//! threshold** (§5) — separation is reported, never used to admit/reject.
//!
//! The full E1–E7 matrix must run in the authoritative WSL environment against a
//! real caller-provided model before any Go recommendation; a stub run is
//! structural only and is labelled as such.

use haremcore_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryScope, LogicalSeq, MemoryContent,
    MemoryId, MemoryResult, RevisionId,
};
use haremcore_core::session::{CharacterId, SessionId};

use crate::embedding::metadata::BackendKind;
use crate::embedding::{EmbeddingAdapter, EmbeddingError};
use crate::lexical;
use crate::semantic::rank_universe;

/// One evaluation document (a would-be Active head body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalDoc {
    pub memory: MemoryId,
    pub body: String,
}

/// A single evaluation fixture (proposal; Owner-accepted baseline pending, C-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalFixture {
    /// Fixture label (e.g. `E1-chinese`).
    pub name: String,
    /// The scope all documents belong to.
    pub scope: CharacterMemoryScope,
    /// The candidate documents.
    pub docs: Vec<EvalDoc>,
    /// The query text.
    pub query: String,
    /// Memory ids expected to be *positive* (relevant) for `query`.
    pub positives: Vec<MemoryId>,
    /// Memory ids expected to be *distractors* (irrelevant/contaminating).
    pub distractors: Vec<MemoryId>,
}

/// A minimal in-memory [`ActiveMemoryHeadSource`] for evaluation and tests.
///
/// Deterministic: heads are returned in `(seq asc, memory asc)` order for the
/// requested scope only (scope isolation, JI-7).
#[derive(Debug, Clone, Default)]
pub struct InMemoryHeadSource {
    heads: Vec<ActiveMemoryHead>,
}

impl InMemoryHeadSource {
    /// Empty source.
    pub fn new() -> Self {
        Self { heads: Vec::new() }
    }

    /// Add a head with an explicit sequence and content body.
    pub fn push(&mut self, head: ActiveMemoryHead) {
        self.heads.push(head);
    }

    /// Build heads from a fixture (seq assigned by document order).
    pub fn from_fixture(fixture: &EvalFixture) -> Self {
        let mut src = Self::new();
        for (i, doc) in fixture.docs.iter().enumerate() {
            src.push(ActiveMemoryHead {
                memory: doc.memory.clone(),
                head: RevisionId::new(format!("{}#head", doc.memory.as_str())),
                scope: fixture.scope.clone(),
                content: MemoryContent::new(doc.body.clone(), 1),
                seq: LogicalSeq(i as u64),
            });
        }
        src
    }
}

impl ActiveMemoryHeadSource for InMemoryHeadSource {
    fn active_memory_heads_for(
        &self,
        scope: &CharacterMemoryScope,
    ) -> MemoryResult<Vec<ActiveMemoryHead>> {
        let mut out: Vec<ActiveMemoryHead> = self
            .heads
            .iter()
            .filter(|h| &h.scope == scope)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.memory.cmp(&b.memory)));
        Ok(out)
    }
}

/// Automatic ranking evidence for one fixture (no threshold, §11/§5).
#[derive(Debug, Clone, PartialEq)]
pub struct EvalEvidence {
    pub fixture: String,
    /// Backend kind that produced the evidence (Stub => structural only, JI-8).
    pub backend_kind: BackendKind,
    pub model_id: String,
    pub config_id: String,
    pub dimension: u32,
    /// `(memory, semantic_position, semantic_similarity)` for each positive.
    pub positive_positions: Vec<(MemoryId, Option<u64>, Option<f32>)>,
    /// `(memory, semantic_position, semantic_similarity)` for each distractor.
    pub distractor_positions: Vec<(MemoryId, Option<u64>, Option<f32>)>,
    /// `min(positive sim) - max(distractor sim)`; reported, never thresholded.
    pub score_separation: Option<f32>,
    /// Semantic ranked-universe order (Memory ids).
    pub semantic_order: Vec<MemoryId>,
    /// B6c1 lexical order (Memory ids) for the same query.
    pub lexical_order: Vec<MemoryId>,
}

/// Run one fixture through the semantic ranked universe + lexical branches.
///
/// Records positions/scores/separation/order only. A backend fault is surfaced
/// as [`EmbeddingError`] so the caller can honestly mark the run degraded.
pub fn run_fixture<A: EmbeddingAdapter + ?Sized>(
    adapter: &A,
    fixture: &EvalFixture,
) -> Result<EvalEvidence, EmbeddingError> {
    let source = InMemoryHeadSource::from_fixture(fixture);
    let heads = source
        .active_memory_heads_for(&fixture.scope)
        .map_err(|_| EmbeddingError::ArtifactUnavailable)?;

    let hints = rank_universe(adapter, &fixture.query, &heads)?;

    let position_of = |m: &MemoryId| hints.iter().position(|h| &h.memory == m);
    let sim_of = |m: &MemoryId| {
        hints
            .iter()
            .find(|h| &h.memory == m)
            .map(|h| h.similarity.value())
    };

    let positive_positions: Vec<_> = fixture
        .positives
        .iter()
        .map(|m| (m.clone(), position_of(m).map(|p| p as u64), sim_of(m)))
        .collect();
    let distractor_positions: Vec<_> = fixture
        .distractors
        .iter()
        .map(|m| (m.clone(), position_of(m).map(|p| p as u64), sim_of(m)))
        .collect();

    let min_pos = fixture
        .positives
        .iter()
        .filter_map(&sim_of)
        .fold(None, |acc: Option<f32>, s| {
            Some(acc.map_or(s, |a| a.min(s)))
        });
    let max_dis = fixture
        .distractors
        .iter()
        .filter_map(sim_of)
        .fold(None, |acc: Option<f32>, s| {
            Some(acc.map_or(s, |a| a.max(s)))
        });
    let score_separation = match (min_pos, max_dis) {
        (Some(p), Some(d)) => Some(p - d),
        _ => None,
    };

    let semantic_order: Vec<MemoryId> = hints.iter().map(|h| h.memory.clone()).collect();

    // Lexical order via B6c1 metric over the same heads.
    let grams = lexical::prepare_query(&fixture.query)
        .map_err(|_| EmbeddingError::QueryEmbedFailed("lexical prep".into()))?;
    let mut lex: Vec<(
        MemoryId,
        LogicalSeq,
        crate::attribution::LexicalScoreEvidence,
    )> = Vec::new();
    for h in &heads {
        if let Some(ev) = lexical::score_document(&grams, &h.content.body)
            .map_err(|_| EmbeddingError::DocumentEmbedFailed("lexical score".into()))?
        {
            lex.push((h.memory.clone(), h.seq, ev));
        }
    }
    lex.sort_by(|a, b| {
        lexical::score_desc(&a.2, &b.2)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    let lexical_order: Vec<MemoryId> = lex.into_iter().map(|(m, _, _)| m).collect();

    let meta = adapter.metadata();
    Ok(EvalEvidence {
        fixture: fixture.name.clone(),
        backend_kind: meta.backend_kind,
        model_id: meta.model_id.clone(),
        config_id: meta.config_id.0.clone(),
        dimension: meta.dimension,
        positive_positions,
        distractor_positions,
        score_separation,
        semantic_order,
        lexical_order,
    })
}

/// A small scope helper for fixtures/tests.
pub fn scope(session: &str, character: &str) -> CharacterMemoryScope {
    CharacterMemoryScope::new(
        SessionId::new(session.to_string()),
        CharacterId::new(character.to_string()),
    )
}

/// An **initial** executor fixture proposal spanning the E1–E7 concerns (C-3).
///
/// These Chinese/paraphrase/positive/negative relationships are a proposal only;
/// the Owner/architect must accept the formal acceptance baseline. Kept small and
/// deterministic; real-model runs will exercise the same shapes.
pub fn proposed_baseline() -> Vec<EvalFixture> {
    let s = scope("session-eval", "character-eval");
    let d = |m: &str, body: &str| EvalDoc {
        memory: MemoryId::new(m.to_string()),
        body: body.to_string(),
    };
    let mid = |m: &str| MemoryId::new(m.to_string());

    vec![
        // E1 Chinese semantic: query about a pet should surface the pet fact.
        EvalFixture {
            name: "E1-chinese".to_string(),
            scope: s.clone(),
            docs: vec![
                d("m-cat", "她养了一只橘色的猫，名字叫小橘。"),
                d("m-job", "她是一名在医院工作的护士。"),
                d("m-city", "她出生在一个靠海的南方城市。"),
            ],
            query: "她的宠物是什么？".to_string(),
            positives: vec![mid("m-cat")],
            distractors: vec![mid("m-job"), mid("m-city")],
        },
        // E2 paraphrase: a differently-worded query for the same fact.
        EvalFixture {
            name: "E2-paraphrase".to_string(),
            scope: s.clone(),
            docs: vec![
                d("m-cat", "她养了一只橘色的猫，名字叫小橘。"),
                d("m-job", "她是一名在医院工作的护士。"),
            ],
            query: "家里有没有饲养的小动物？".to_string(),
            positives: vec![mid("m-cat")],
            distractors: vec![mid("m-job")],
        },
        // E3 contamination: a lexically-overlapping distractor must not dominate.
        EvalFixture {
            name: "E3-contamination".to_string(),
            scope: s.clone(),
            docs: vec![
                d("m-cat", "她养了一只橘色的猫。"),
                d("m-catword", "猫猫猫猫猫，这是一句无意义的重复。"),
            ],
            query: "她养的宠物".to_string(),
            positives: vec![mid("m-cat")],
            distractors: vec![mid("m-catword")],
        },
    ]
}
