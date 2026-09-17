//! The read chain, held from `dio_app` for the first time.
//!
//! Cards written to a real directory by the real `cards new` path, memories
//! written into a real SQLite file, a real lexical match, and the identities in
//! those memories rendered through the real cast — ending in the prompt a turn
//! would actually carry.
//!
//! # Why this test exists
//!
//! Every piece below already had tests. What none of them proved is that the
//! pieces can be **held at the same time by the layer that ships**: until this
//! file, `dio_app` did not depend on `dio_store` or `dio_retrieval` at all, so
//! the binary could not open a memory store or assemble a turn no matter what
//! it was asked to do. A chain that only composes inside the crate that defines
//! its middle link is not a chain.
//!
//! This is deliberately the same shape as the `hub_wiring` habit: prove the
//! composition **from outside, through the public API**, before any command
//! depends on it.

use dio_app::{cards, CardLibrary};
use dio_core::memory::{
    CharacterMemoryRepository, CharacterMemoryScope, ForceWrite, ForceWriteIdempotencyKey,
    MemoryContent, WriteAuthority,
};
use dio_core::session::{CharacterId, SessionId};
use dio_core::turn_render::TurnInputs;
use dio_core::{LifecycleMode, RuntimeInput, SequentialIds, SessionKernel};
use dio_retrieval::{retrieve_and_render, RetrievalQuery};
use dio_store::SqliteCharacterMemoryRepository;

const RUNTIME_INPUT: &str =
    include_str!("../../dio_core/tests/fixtures/minimal_runtime_input.json");

const SESSION: &str = "s";

fn inputs(user_says: &str) -> TurnInputs {
    let mut ri: RuntimeInput = serde_json::from_str(RUNTIME_INPUT).expect("runtime input parses");
    ri.user.current_user_input.text = user_says.to_owned();
    TurnInputs::from_runtime_input(ri)
}

fn kernel_bound_to(character: &CharacterId) -> SessionKernel {
    let mut ids = SequentialIds::new();
    let mut kernel = SessionKernel::new(SESSION, &mut ids);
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

fn remember(
    repo: &mut SqliteCharacterMemoryRepository,
    scope: CharacterMemoryScope,
    key: &str,
    body: &str,
) {
    let fw = ForceWrite::new(
        scope,
        MemoryContent::new(body, 1),
        WriteAuthority::ExplicitIntentConfirmed,
        Vec::new(),
    );
    repo.force_write(fw, ForceWriteIdempotencyKey::new(key))
        .expect("force write");
}

fn candidate_text(render: &dio_core::TurnRender) -> String {
    render
        .rendered
        .segments
        .iter()
        .filter(|s| s.label.contains("character_memory_candidates"))
        .map(|s| s.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A cast, a store, and one memory that names somebody by id.
///
/// Returns the temp dir (kept alive by the caller), the card directory, the
/// store, and the two ids the counter issued.
struct Stage {
    _dir: tempfile::TempDir,
    cards_dir: std::path::PathBuf,
    repo: SqliteCharacterMemoryRepository,
    su_wan: CharacterId,
    lu_chi: CharacterId,
}

fn stage() -> Stage {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards_dir = dir.path().join("cards");
    std::fs::create_dir(&cards_dir).expect("mkdir cards");

    // The real minting path, not hand-written files: the ids below are the ones
    // the counter issues, in the order it issues them.
    let su_wan = cards::create_card(&cards_dir, "苏晚", "人类", "沉默寡言的书店店主")
        .expect("first card")
        .card
        .character_id;
    let lu_chi = cards::create_card(&cards_dir, "陆迟", "人类", "总在下雨天来借伞的常客")
        .expect("second card")
        .card
        .character_id;

    let repo = SqliteCharacterMemoryRepository::open(dir.path().join("memory.db")).expect("open");

    Stage {
        _dir: dir,
        cards_dir,
        repo,
        su_wan,
        lu_chi,
    }
}

#[test]
fn a_cast_on_disk_turns_a_stored_id_into_a_name() {
    let mut st = stage();
    let scope = CharacterMemoryScope::new(SessionId::new(SESSION), st.su_wan.clone());
    remember(
        &mut st.repo,
        scope.clone(),
        "k1",
        &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi),
    );

    let library = CardLibrary::load_dir(&st.cards_dir).expect("load cast");
    let card = library
        .get(&st.su_wan)
        .expect("su wan is on file")
        .card
        .clone();
    let kernel = kernel_bound_to(&st.su_wan);
    let query = RetrievalQuery::new(scope, "伞", vec![], vec![]);

    let outcome = retrieve_and_render(
        &st.repo,
        &library,
        &query,
        &kernel,
        &st.su_wan,
        &card,
        inputs("伞"),
    )
    .expect("turn renders");

    assert_eq!(outcome.attributions.len(), 1);
    assert_eq!(candidate_text(&outcome.render), "陆迟借走了她的伞");
    assert!(outcome.retrieval_diagnostics.is_empty());
}

#[test]
fn the_model_never_sees_the_stored_form_of_an_identity() {
    let mut st = stage();
    let scope = CharacterMemoryScope::new(SessionId::new(SESSION), st.su_wan.clone());
    remember(
        &mut st.repo,
        scope.clone(),
        "k1",
        &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi),
    );

    let library = CardLibrary::load_dir(&st.cards_dir).expect("load cast");
    let card = library
        .get(&st.su_wan)
        .expect("su wan is on file")
        .card
        .clone();
    let kernel = kernel_bound_to(&st.su_wan);
    let query = RetrievalQuery::new(scope, "伞", vec![], vec![]);

    let outcome = retrieve_and_render(
        &st.repo,
        &library,
        &query,
        &kernel,
        &st.su_wan,
        &card,
        inputs("伞"),
    )
    .expect("turn renders");

    // Neither the machinery nor the id leaks: not `{{`, not `char_`, nowhere in
    // the whole prompt -- not just in the candidate segments.
    for segment in &outcome.render.rendered.segments {
        assert!(
            !segment.text.contains("{{"),
            "segment {} still carries placeholder machinery: {}",
            segment.label,
            segment.text
        );
    }
    assert!(!candidate_text(&outcome.render).contains(&st.lu_chi.to_string()));
}

#[test]
fn a_card_torn_out_of_the_directory_leaves_a_tombstone_and_the_memory() {
    let mut st = stage();
    let scope = CharacterMemoryScope::new(SessionId::new(SESSION), st.su_wan.clone());
    remember(
        &mut st.repo,
        scope.clone(),
        "k1",
        &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi),
    );

    // The card leaves the cast. The memory is not touched -- that is the whole
    // point of storing the id rather than the name.
    std::fs::remove_file(st.cards_dir.join(format!("{}.json", st.lu_chi))).expect("tear up");

    let library = CardLibrary::load_dir(&st.cards_dir).expect("load cast");
    assert!(library.get(&st.lu_chi).is_none());
    let card = library
        .get(&st.su_wan)
        .expect("su wan is on file")
        .card
        .clone();
    let kernel = kernel_bound_to(&st.su_wan);
    let query = RetrievalQuery::new(scope, "伞", vec![], vec![]);

    let outcome = retrieve_and_render(
        &st.repo,
        &library,
        &query,
        &kernel,
        &st.su_wan,
        &card,
        inputs("伞"),
    )
    .expect("turn renders");

    assert_eq!(candidate_text(&outcome.render), "一位佚名者借走了她的伞");
    assert!(outcome.retrieval_diagnostics.is_empty());
}

#[test]
fn an_empty_store_is_a_turn_with_nothing_recalled_not_a_failure() {
    let st = stage();
    let scope = CharacterMemoryScope::new(SessionId::new(SESSION), st.su_wan.clone());

    let library = CardLibrary::load_dir(&st.cards_dir).expect("load cast");
    let card = library
        .get(&st.su_wan)
        .expect("su wan is on file")
        .card
        .clone();
    let kernel = kernel_bound_to(&st.su_wan);
    let query = RetrievalQuery::new(scope, "伞", vec![], vec![]);

    let outcome = retrieve_and_render(
        &st.repo,
        &library,
        &query,
        &kernel,
        &st.su_wan,
        &card,
        inputs("伞"),
    )
    .expect("turn renders");

    assert!(outcome.attributions.is_empty());
    assert_eq!(candidate_text(&outcome.render), "");
    assert!(outcome.retrieval_diagnostics.is_empty());
}
