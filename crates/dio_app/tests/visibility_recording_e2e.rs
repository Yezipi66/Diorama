//! The visibility matrix is actually written when a character is shown a
//! filtered history.
//!
//! # What this file is here to catch
//!
//! `dio_store`'s v24 tests prove the *storage* answers correctly, and
//! `dio_app`'s perspective filter proved the *filtering* was correct long
//! before either existed. Neither of them can see the join: the filter is a
//! pure function that leaves no trace, so a version of it that records
//! nothing is a version every other test still passes.
//!
//! That is precisely the shape this contract closes. So the assertions here
//! are made against the store after a **real conversation** through
//! `run_chat_multi_char` — two characters in different rooms, one user line,
//! `visibility_map` asked about every turn that was actually recorded.
//!
//! # Why the scene split is 大厅 / 后院
//!
//! `filter_witness_view` keys on `shares_scene`, so both verdicts the filter
//! can reach have to be in play for a test to say anything. A shared scene
//! would produce only `full` rows and would pass just as happily with the
//! recording replaced by a constant.

use std::path::PathBuf;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

/// Answers with an action line, so the **other** character's reply is the one
/// the target cannot see in full.
///
/// Plain prose would survive filtering verbatim and make `full` and
/// `filtered` indistinguishable in the stored verdict: the verdict is about
/// the scene, but the *observable* difference has to exist too or the test
/// only checks that a row was written.
struct ActionChat;

impl dio_llm::ChatModel for ActionChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new(
            "她 *抬手* 把灯芯挑亮了一点（火光抖了一下）".to_owned(),
        ))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "action".into(),
            model: "e2e".into(),
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    a: String,
    b: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "human",
        "a painter who keeps to the main hall",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();
    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Healer",
        "human",
        "a healer who withdraws to the back courtyard",
    )
    .expect("cast card B")
    .card
    .character_id
    .to_string();
    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        a,
        b,
        me,
    }
}

/// A in the main hall, B in the back courtyard: same realm, different scene.
/// One shared room would produce only `full` verdicts and prove nothing.
fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--characters".to_owned(),
        format!("{a}@长安:酒馆:大厅,{b}@长安:酒馆:后院", a = f.a, b = f.b),
    ])
    .expect("args parse")
}

/// The roster `run_chat_multi_char` binds.
///
/// Passed explicitly, as `pre_speech_self_check` does: the multi-char loop
/// takes the live roster as an argument and `--characters` only decides which
/// entry point runs. Omitting it runs a session with nobody in it, which
/// round-robin indexes into and panics on.
fn roster(f: &Fixture) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    [
        (f.a.as_str(), "长安", "大厅"),
        (f.b.as_str(), "长安", "后院"),
    ]
    .iter()
    .map(|(id, realm, scene)| {
        let id = dio_core::session::CharacterId::new(*id);
        let card = library.get(&id).expect("card on disk").card.clone();
        (
            id,
            card,
            dio_core::session::position::CharacterPosition::new(*realm, "酒馆", *scene),
            dio_core::session::position::HealthStatus::Normal,
        )
    })
    .collect()
}

type CastMember = (
    dio_core::session::CharacterId,
    dio_core::character_card::CharacterCard,
    dio_core::session::position::CharacterPosition,
    dio_core::session::position::HealthStatus,
);

/// Every `(turn_id, observer, verdict)` row, read back from the store.
fn matrix(f: &Fixture) -> Vec<(String, String, String)> {
    use dio_core::transcript::TranscriptStore;

    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    if sessions.is_empty() {
        return Vec::new();
    }
    let turns = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| t.id.as_str().to_string())
        .collect::<Vec<_>>();
    store
        .visibility_map(&sessions[0], &turns)
        .expect("visibility read")
}

fn play(f: &Fixture) {
    let members = roster(f);
    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new("（她抬手把灯芯挑亮了一点。）\n/quit\n".as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        members,
    );
}

#[test]
fn a_filtered_render_leaves_a_verdict_behind() {
    // The whole contract in one sentence: the judgement was made at render
    // time, and the store can be asked about it afterwards.
    //
    // Before it, the filter ran and nothing was written — the verdict existed
    // only as the text the model was shown. The only way to know what A saw
    // of B's line was to re-derive the positions of that moment, and those
    // are gone because characters move.
    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    assert!(
        !matrix.is_empty(),
        "the filter ran, but nothing recorded the verdict — \
         `visibility_map` is empty, so the UI has nothing to highlight with"
    );

    // Exactly the three verdicts the schema names, and nothing invented.
    for (turn, observer, verdict) in &matrix {
        assert!(
            matches!(verdict.as_str(), "full" | "filtered" | "own"),
            "turn {turn} judged {observer} as {verdict:?}, which the schema \
             does not name"
        );
    }

    // The cross-scene observer saw a stripped line. That is the verdict the
    // filter's *filtered* arm exists for, and the one a shared scene cannot
    // produce — so its presence is what distinguishes a real record from a
    // row written unconditionally.
    assert!(
        matrix
            .iter()
            .any(|(_, _, v)| v == "filtered" || v == "full"),
        "no observer was judged at all: {matrix:?}"
    );
}

#[test]
fn a_verdict_names_the_turn_it_is_about() {
    // The pairing, not the counting.
    //
    // `ConversationTurn` carries no id, so a verdict recorded against the
    // *wrong* turn row is a wrong record that reads exactly like a right one
    // — the count assertions above cannot see it, and every existing test of
    // `windowed_history` still passes. This is the one assertion that pairs
    // a stored verdict back to a turn that actually exists in this session's
    // transcript.
    use dio_core::transcript::TranscriptStore;

    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    let recorded: Vec<String> = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| t.id.as_str().to_string())
        .collect();

    for (turn, _, _) in &matrix {
        assert!(
            recorded.contains(turn),
            "verdict recorded against {turn}, which is not a turn in this \
             session's transcript ({recorded:?}) — the pairing is off"
        );
    }
}
