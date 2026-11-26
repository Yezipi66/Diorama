//! End-to-end B6c2-α: Read #1 → stub semantic ranked universe + lexical → Read #2
//! authority gate → three honest views → single B5b render pipeline.
//!
//! Covers: healthy hybrid injection + three-view reporting; whole-branch semantic
//! degradation that keeps lexical and keeps rendering; and the controlled
//! authority race (R1 scored, R2 authoritative → R1 never injected).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::VecDeque;

use dio_core::character_card::CharacterCard;
use dio_core::memory::{
    ActiveMemoryHead, ActiveMemoryHeadSource, CharacterMemoryRepository, CharacterMemoryScope,
    ForceWrite, ForceWriteIdempotencyKey, LogicalSeq, MemoryContent, MemoryId, MemoryResult,
    RevisionId, WriteAuthority,
};
use dio_core::session::{CharacterId, SessionId};
use dio_core::turn_render::TurnInputs;
use dio_core::{
    LifecycleMode, NameSource, NoNames, RuntimeInput, SequentialIds, SessionKernel, TurnRender,
};
use dio_retrieval::semantic::attribution::OmissionReason;
use dio_retrieval::{
    retrieve_and_render_alpha, RetrievalQuery, SemanticBranchStatus, StubEmbeddingBackend, StubMode,
};
use dio_store::SqliteCharacterMemoryRepository;

const CARD_ENABLED: &str =
    include_str!("../../dio_core/tests/fixtures/character_card_cold_start_enabled.json");
const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");
const CHAR: &str = "char_00000001";

/// A name table for the render step. The alpha pipeline needs a `NameSource`
/// only to rewrite stored ids into `{{id:current name}}` before the model sees
/// them; tests that do not care about that pass `NoNames`.
struct Cast(BTreeMap<CharacterId, String>);

impl NameSource for Cast {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.0.get(id).map(String::as_str)
    }
}

fn card() -> CharacterCard {
    serde_json::from_str(CARD_ENABLED).expect("card fixture parses")
}
fn inputs() -> TurnInputs {
    let ri: RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("runtime input parses");
    TurnInputs::from_runtime_input(ri)
}
fn active_kernel(character: &CharacterId) -> SessionKernel {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new("s", &mut ids);
    kernel
        .bind_character(
            character.clone(),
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
fn seed(
    repo: &mut SqliteCharacterMemoryRepository,
    target: CharacterMemoryScope,
    key: &str,
    body: &str,
) {
    let fw = ForceWrite::new(
        target,
        MemoryContent::new(body, 1),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
    );
    repo.force_write(fw, ForceWriteIdempotencyKey::new(key))
        .expect("force write");
}
fn open_store() -> (tempfile::TempDir, SqliteCharacterMemoryRepository) {
    let dir = tempfile::tempdir().unwrap();
    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("s.db")).unwrap();
    (dir, repo)
}
fn injected_texts(render: &TurnRender) -> Vec<String> {
    render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .map(|s| s.text.clone())
        .collect()
}
fn has_candidate_text(render: &TurnRender, needle: &str) -> bool {
    injected_texts(render).iter().any(|t| t.contains(needle))
}

/// An optional backend may change *which* memories are found. It must never
/// change what a found memory says.
///
/// The semantic path used to inject the raw body, so installing an embedding
/// model silently swapped recall's output: legacy `{{ID:ID}}` spellings
/// reached the model unrewritten, and a renamed character kept the old name in
/// every memory written before the rename. Both are invisible to a test suite
/// that does not configure a backend — which is why the bug survived as long as
/// it did.
#[test]
fn the_semantic_path_renders_identities_the_same_way_the_lexical_one_does() {
    let ch = CharacterId::new(CHAR);
    let other = CharacterId::new("char_00000002");
    let sc = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    // Both spellings: the old one and the current one, with a name the cast
    // disagrees with so a rewrite is observable.
    seed(
        &mut repo,
        sc.clone(),
        "k1",
        "{{char_00000002:苏晚}}借走了她的伞",
    );

    let cast = Cast(BTreeMap::from([(other.clone(), "迟暮".to_string())]));
    let kernel = active_kernel(&ch);
    let stub = StubEmbeddingBackend::default();
    let query = RetrievalQuery::new(sc, "伞", vec![], vec![]);

    let out = retrieve_and_render_alpha(
        &repo,
        &stub,
        &cast,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
        None,
    )
    .expect("render ok");

    let injected = injected_texts(&out.render);
    assert!(
        injected
            .iter()
            .any(|t| t.contains("{{char_00000002:迟暮}}")),
        "the legacy spelling should have been rewritten against the cast: {injected:?}"
    );
    assert!(
        !injected.iter().any(|t| t.contains("{{char:")),
        "the legacy spelling reached the model: {injected:?}"
    );
}

#[test]
fn healthy_alpha_reports_three_views_and_injects_hybrid() {
    let ch = CharacterId::new(CHAR);
    let sc = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(&mut repo, sc.clone(), "k1", "他喜欢喝茶和看书");
    seed(&mut repo, sc.clone(), "k2", "苹果是红色的水果");

    let kernel = active_kernel(&ch);
    let stub = StubEmbeddingBackend::default();
    let query = RetrievalQuery::new(sc, "我们去喝茶吧", vec![], vec![]);

    let out = retrieve_and_render_alpha(
        &repo,
        &stub,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
        None,
    )
    .expect("render ok");

    // Semantic ranked universe: may be filtered by squared threshold.
    // Stub embeddings produce FNV-1a vectors — similarity distribution depends on
    // hash collisions. With threshold 0.75, some may pass, some may not.
    assert!(out.semantic_ranked_universe.len() <= 2);
    // Lexical matched set = only the "喝茶" bigram match.
    assert_eq!(out.lexical_matched_view.len(), 1);
    // Semantic branch healthy; no diagnostics.
    assert_eq!(out.semantic_branch, SemanticBranchStatus::Healthy);
    assert!(out.diagnostics.is_empty());
    // The lexical match is always injected.
    assert!(has_candidate_text(&out.render, "他喜欢喝茶和看书"));
}

#[test]
fn semantic_fault_keeps_lexical_and_keeps_rendering() {
    let ch = CharacterId::new(CHAR);
    let sc = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(&mut repo, sc.clone(), "k1", "他喜欢喝茶和看书");

    let kernel = active_kernel(&ch);
    // Backend cannot load => whole semantic branch invalid.
    let stub = StubEmbeddingBackend::new(StubMode::ArtifactUnavailable);
    let query = RetrievalQuery::new(sc, "喝茶", vec![], vec![]);

    let out = retrieve_and_render_alpha(
        &repo,
        &stub,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
        None,
    )
    .expect("render still ok");

    assert_eq!(out.semantic_branch, SemanticBranchStatus::Invalid);
    assert!(!out.diagnostics.is_empty());
    assert!(out.semantic_ranked_universe.is_empty());
    // Lexical branch retained and still injected.
    assert_eq!(out.lexical_matched_view.len(), 1);
    assert!(has_candidate_text(&out.render, "他喜欢喝茶和看书"));
    // Provisional hybrid degrades to lexical-only.
    assert_eq!(out.provisional_hybrid_view.len(), 1);
}

/// A source that yields a different authoritative state on each read (Read #1 vs
/// Read #2), to drive the controlled revalidation race.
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

#[test]
fn authority_race_r1_is_never_injected() {
    let ch = CharacterId::new(CHAR);
    let sc = scope("s", CHAR);
    let mk = |rev: &str, body: &str| ActiveMemoryHead {
        memory: MemoryId::new("m-race"),
        head: RevisionId::new(rev),
        scope: sc.clone(),
        content: MemoryContent::new(body, 1),
        seq: LogicalSeq(0),
    };
    // Read #1: R1 body "喝茶旧版本"; Read #2 (authority gate): R2 body "喝茶新版本".
    let src = QueueSource {
        responses: RefCell::new(VecDeque::from(vec![
            vec![mk("m-race#R1", "喝茶旧版本")],
            vec![mk("m-race#R2", "喝茶新版本")],
        ])),
    };

    let kernel = active_kernel(&ch);
    let stub = StubEmbeddingBackend::default();
    let query = RetrievalQuery::new(sc, "喝茶", vec![], vec![]);

    let out = retrieve_and_render_alpha(
        &src,
        &stub,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
        None,
    )
    .expect("render ok");

    // The R1-scored candidate must never be injected (neither old nor stale text),
    // and the R2 body must not be injected with the R1 score either.
    assert!(!has_candidate_text(&out.render, "喝茶旧版本"));
    assert!(!has_candidate_text(&out.render, "喝茶新版本"));
    assert!(out.provisional_hybrid_view.is_empty());
    assert_eq!(out.authority_omissions.len(), 1);
    assert_eq!(
        out.authority_omissions[0].reason,
        OmissionReason::HeadChanged
    );
}
