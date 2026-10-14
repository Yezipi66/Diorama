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
//! `run_chat_multi_char` — two characters in different rooms, two user lines
//! so the cross-scene observer is guaranteed to speak, `visibility_map` asked
//! about every turn that was actually recorded.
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

/// The piped script of lines the user types into the session below.
///
/// # Why two lines and not one
///
/// A verdict is only reached when the render window contains *another
/// character's* line — the observer's own line is judged `own` by construction,
/// and a window holding nothing but the user's line has no character turn to
/// filter at all. So the recording the join is about can only happen from the
/// **second** character to speak.
///
/// The first user line, however, gets exactly one guaranteed response and then
/// hands the loop over to the director's decay: whether a second character
/// answers the same user line is a probabilistic draw
/// (`MultiCharDirector::should_continue`, geometric q=0.7), which is a ~30%
/// chance of recording nothing. A test that rides that flip is a flaky test.
///
/// Prompting a second time settles it: each user line opens with
/// `consecutive_responses == 0`, where decay always allows one response. Two
/// lines therefore guarantee at least one cross-observer judgement
/// (A 大厅 ↔ B 后院) without the loop ever needing to draw twice in a row.
fn script() -> &'static str {
    "（她抬手把灯芯挑亮了一点。）\n（后院的灯也亮了。）\n/quit\n"
}

fn play(f: &Fixture) {
    let members = roster(f);
    let mut out: Vec<u8> = Vec::new();
    let _turns = run_chat_multi_char(
        &args(f),
        &dio_app::Settings::default(),
        &mut PipedLines::new(script().as_bytes()),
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
    //
    // `filtered` alone, not "filtered or full": the cast is split across two
    // scenes, so every cross-observer row must reach the filtered arm. A
    // record that only ever says `full` is the same constant the intro of this
    // file says the contract exists to catch.
    assert!(
        matrix.iter().any(|(_, _, v)| v == "filtered"),
        "no cross-scene observer was judged `filtered`: {matrix:?}"
    );
}

#[test]
fn a_verdict_is_attributed_to_the_observer_it_is_about() {
    // The direction, not just the presence.
    //
    // `filtered` and `full` describe what *someone else* said, and `own`
    // describes what the observer itself said. A recording that paired a turn
    // with the wrong observer would satisfy every assertion above — the row
    // exists, the turn exists, a `filtered` exists somewhere — while attributing
    // B's line to A. This is the check that pins the direction: a `own` row
    // must be about the observer's own line, and a cross row must not be.
    use dio_core::transcript::TranscriptStore;

    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    assert!(!sessions.is_empty(), "the conversation recorded no session");
    let turns: Vec<(String, String)> = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| (t.id.as_str().to_string(), t.speaker.as_str().to_string()))
        .collect();

    let speaker_of = |turn: &str| -> String {
        turns
            .iter()
            .find(|(id, _)| id == turn)
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| panic!("verdict recorded against {turn}, which is not a turn"))
    };

    assert!(!matrix.is_empty(), "no verdict was recorded at all");

    for (turn, observer, verdict) in &matrix {
        let speaker = speaker_of(turn);
        match verdict.as_str() {
            // The observer is the speaker. The filter never asks about this
            // pair, so the only way to get it right is to be looking at the
            // observer when the row is written.
            "own" => assert_eq!(
                &speaker, observer,
                "{observer} was handed its own verdict for {turn}, spoken by {speaker}"
            ),
            // Cross-observer: judged about the *other* character's line.
            _ => assert_ne!(
                &speaker, observer,
                "{observer} was judged on {turn}, which {speaker} said about itself"
            ),
        }
    }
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
