//! End-to-end B6c1: Store -> Active Head read -> lexical match -> projection ->
//! candidate injection -> single authoritative B5b render pipeline.
//!
//! Also asserts the B5b regression invariant: a no-match turn renders
//! byte-identically to the candidate-free `render_binding`.

use dio_core::character_card::CharacterCard;
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, WriteAuthority,
};
use dio_core::session::{CharacterId, SessionId};
use dio_core::turn_render::{render_binding, TurnInputs};
use dio_core::{LifecycleMode, NameSource, NoNames, RuntimeInput, SequentialIds, SessionKernel};
use dio_retrieval::{retrieve_and_render, RetrievalDiagnostic, RetrievalQuery};
use dio_store::SqliteCharacterMemoryRepository;

const CARD_ENABLED: &str =
    include_str!("../../dio_core/tests/fixtures/character_card_cold_start_enabled.json");
const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");

const CHAR: &str = "char_00000001";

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

/// A cast that knows exactly the characters a test says it knows.
struct Cast(std::collections::BTreeMap<CharacterId, String>);

impl Cast {
    fn of(pairs: &[(&str, &str)]) -> Self {
        Cast(
            pairs
                .iter()
                .map(|(id, name)| (CharacterId::new(*id), (*name).to_string()))
                .collect(),
        )
    }
}

impl NameSource for Cast {
    fn name_of(&self, id: &CharacterId) -> Option<&str> {
        self.0.get(id).map(String::as_str)
    }
}

fn candidate_count(render: &dio_core::TurnRender) -> usize {
    render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .count()
}

fn has_candidate_text(render: &dio_core::TurnRender, needle: &str) -> bool {
    render
        .rendered
        .segments
        .iter()
        .any(|s| s.label.contains("character_memory_candidates") && s.text.contains(needle))
}

#[test]
fn matched_memory_is_projected_and_injected() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(&mut repo, mem_scope.clone(), "k1", "他喜欢喝茶和看书");
    seed(&mut repo, mem_scope.clone(), "k2", "苹果是红色的水果");

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "我们去喝茶吧", vec![], vec![]);

    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("render ok");

    // "喝茶" bigram matches only the first memory.
    assert!(has_candidate_text(&outcome.render, "他喜欢喝茶和看书"));
    assert!(!has_candidate_text(&outcome.render, "苹果是红色的水果"));
    assert_eq!(outcome.attributions.len(), 1);
    assert_eq!(outcome.attributions[0].position, 0);
    assert!(outcome.retrieval_diagnostics.is_empty());
}

#[test]
fn no_match_renders_identically_to_candidate_free_binding() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(&mut repo, mem_scope.clone(), "k1", "苹果是红色的水果");

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "完全无关的查询词", vec![], vec![]);

    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("render ok");
    let baseline = render_binding(&kernel, &ch, &card(), inputs()).expect("baseline ok");

    assert!(outcome.attributions.is_empty());
    assert!(outcome.retrieval_diagnostics.is_empty());
    // No-match is byte-identical to the original single-pipeline render.
    assert_eq!(outcome.render.rendered, baseline.rendered);
}

#[test]
fn empty_scope_is_a_normal_no_match() {
    let ch = CharacterId::new(CHAR);
    let (_dir, repo) = open_store(); // no memories seeded
    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(scope("s", CHAR), "喝茶", vec![], vec![]);

    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("render ok");
    assert!(outcome.attributions.is_empty());
    assert!(outcome.retrieval_diagnostics.is_empty());
    assert_eq!(
        outcome.render.rendered,
        render_binding(&kernel, &ch, &card(), inputs())
            .unwrap()
            .rendered
    );
    // Ensure no BackendUnavailable was emitted for a clean empty read.
    assert!(!outcome
        .retrieval_diagnostics
        .contains(&RetrievalDiagnostic::BackendUnavailable));
}

#[test]
fn complete_matched_set_injects_every_match_in_order() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    // Many matches of the bigram "喝茶" — all must be injected (no top-k).
    for i in 0..40 {
        seed(
            &mut repo,
            mem_scope.clone(),
            &format!("k{i}"),
            &format!("记忆{i}：他喜欢喝茶"),
        );
    }

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);
    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("render ok");

    let injected = outcome
        .render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .count();
    assert_eq!(injected, 40);
    assert_eq!(outcome.attributions.len(), 40);
    // Positions are a dense 0..N range assigned after the final sort.
    let mut positions: Vec<u64> = outcome.attributions.iter().map(|a| a.position).collect();
    positions.sort_unstable();
    assert_eq!(positions, (0..40).collect::<Vec<u64>>());
}

// --- Reading the identities a memory actually stores --------------------------

/// The model gets the id and the name it *currently* goes by, in that order.
///
/// The old version of this test asserted the opposite — that a memory's identity
/// is resolved down to a bare name before the model sees it. That assertion was
/// what the change overturned: a name alone cannot tell two same-named
/// characters apart, and the model is the one place that needs to.
#[test]
fn a_stored_identity_reaches_the_model_as_an_id_and_a_current_name() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(
        &mut repo,
        mem_scope.clone(),
        "k1",
        "{{char_00000002:苏晚}}喜欢喝茶",
    );

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);
    let cast = Cast::of(&[("char_00000002", "苏晚")]);

    let outcome = retrieve_and_render(&repo, &cast, &query, &kernel, &ch, &card(), inputs(), None)
        .expect("render ok");

    assert!(has_candidate_text(
        &outcome.render,
        "{{char_00000002:苏晚}}喜欢喝茶"
    ));
    // The legacy spelling is the machinery that must not reach the model; the
    // braced form is what the model is meant to read.
    assert!(!has_candidate_text(&outcome.render, "{{char:"));
    assert!(outcome.retrieval_diagnostics.is_empty());
}

/// A name stored beside the id beats a name that has since changed.
///
/// The memory says 阿迟; the card says 陆迟; the card wins. A stale name in a
/// prompt is a name the model speaks, so this is the case that decides whether
/// renaming a character fixes their history or leaves it talking to the past.
#[test]
fn a_stored_name_loses_to_the_current_one() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(
        &mut repo,
        mem_scope.clone(),
        "k1",
        "{{char_00000002:阿迟}}喜欢喝茶",
    );

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);
    let cast = Cast::of(&[("char_00000002", "陆迟")]);

    let outcome = retrieve_and_render(&repo, &cast, &query, &kernel, &ch, &card(), inputs(), None)
        .expect("render ok");

    assert!(has_candidate_text(
        &outcome.render,
        "{{char_00000002:陆迟}}喜欢喝茶"
    ));
    assert!(
        !has_candidate_text(&outcome.render, "阿迟"),
        "a renamed character must not still be called by the old name"
    );
}

/// An identity whose card is gone reaches the model with the **name written
/// beside the id**, and keeps the id so it is still an identity.
///
/// The name is not lost with the card: the body carries it, and that is
/// exactly what the reference form is for. A body that carried only an id
/// would have had nothing left to say about a character who left the cast.
#[test]
fn an_identity_with_no_card_reaches_the_model_with_the_name_it_was_written_with() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(
        &mut repo,
        mem_scope.clone(),
        "k1",
        "{{char_00000009:苏晚}}喜欢喝茶",
    );

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);

    // A torn-up card costs the name, not the memory.
    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("render ok");

    assert!(has_candidate_text(
        &outcome.render,
        "{{char_00000009:苏晚}}喜欢喝茶"
    ));
    assert_eq!(outcome.attributions.len(), 1);
    assert!(outcome.retrieval_diagnostics.is_empty());
}

#[test]
fn a_body_that_cannot_be_rendered_is_omitted_not_injected() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    // Seven characters where eight are required: refused, not guessed at.
    seed(
        &mut repo,
        mem_scope.clone(),
        "k1",
        "{{char_0000000:苏晚}}喜欢喝茶",
    );

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);

    let outcome = retrieve_and_render(
        &repo,
        &NoNames,
        &query,
        &kernel,
        &ch,
        &card(),
        inputs(),
        None,
    )
    .expect("a bad body degrades the candidate, never the turn");

    assert_eq!(candidate_count(&outcome.render), 0);
    assert!(outcome.attributions.is_empty());
    assert_eq!(outcome.retrieval_diagnostics.len(), 1);
    assert!(matches!(
        outcome.retrieval_diagnostics[0],
        RetrievalDiagnostic::UnrenderableCandidate { .. }
    ));
}

#[test]
fn omitting_a_candidate_leaves_the_positions_dense() {
    let ch = CharacterId::new(CHAR);
    let mem_scope = scope("s", CHAR);
    let (_dir, mut repo) = open_store();
    seed(
        &mut repo,
        mem_scope.clone(),
        "k1",
        "{{char_00000002:苏晚}}喜欢喝茶",
    );
    seed(
        &mut repo,
        mem_scope.clone(),
        "k2",
        "{{char_0000000:苏晚}}也喜欢喝茶",
    );
    seed(
        &mut repo,
        mem_scope.clone(),
        "k3",
        "{{char_00000003:陆迟}}常常喝茶",
    );

    let kernel = active_kernel(&ch);
    let query = RetrievalQuery::new(mem_scope, "喝茶", vec![], vec![]);
    let cast = Cast::of(&[("char_00000002", "苏晚"), ("char_00000003", "陆迟")]);

    let outcome = retrieve_and_render(&repo, &cast, &query, &kernel, &ch, &card(), inputs(), None)
        .expect("render ok");

    // Two survive, and they are numbered 0 and 1 -- not 0 and 2.
    assert_eq!(candidate_count(&outcome.render), 2);
    assert_eq!(outcome.attributions.len(), 2);
    let mut positions: Vec<u64> = outcome.attributions.iter().map(|a| a.position).collect();
    positions.sort_unstable();
    assert_eq!(positions, vec![0, 1]);
    assert_eq!(outcome.retrieval_diagnostics.len(), 1);
}
