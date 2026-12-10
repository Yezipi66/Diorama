//! The story ruler's `last_settlement` is actually written when the state LLM
//! changes the world.
//!
//! # What this file is here to catch
//!
//! `dio_store`'s v23 tests prove the *storage* answers `last_settlement`
//! correctly, and `dio_app`'s state tests prove the *changes* are applied
//! correctly. What neither of them can see is the join: before this, the three
//! v23 tables had no production writer at all, so a version of the system where
//! the state LLM moves the world correctly and records *nothing* about it
//! passes every one of those tests. The header reads "no settlement yet"
//! forever, which reads as "nothing has ever happened" — the opposite of what
//! a session with a running state lane has produced.
//!
//! So the assertions here are made against the store after a **real
//! conversation** through `run_chat_multi_char`, the same seam
//! `visibility_recording_e2e` uses: two characters, one user line, a state LLM
//! that proposes one real change, and `story_ruler` asked about the result.
//!
//! # Why the change is a position move
//!
//! A health change would work too, but a position move is the change whose
//! *effect* is separately observable in the store: the character is somewhere
//! new afterward. That lets a second test distinguish "the settlement was
//! recorded" from "the settlement was recorded because something, anything,
//! happened" — the recording site could be pinned to a `mutate_card` that the
//! kernel refused and still write a row that looks right.
//!
//! # What is deliberately NOT tested here
//!
//! `world_clock` and `story_acts` have no writer and are not exercised. That
//! is not an accidental gap in this test: the state LLM produces no in-story
//! time, and no act mechanism exists anywhere in the codebase. Both are
//! documented on `record_settlement`. Inventing a writer for either would mean
//! manufacturing a fact, and a header that displays a manufactured story time
//! is worse than one that says "not set".

use std::path::PathBuf;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::session::CharacterId;

/// A chat model that answers plainly — one line, one reply. The state LLM is
/// what is under test here, so the chat side is deliberately inert.
struct PlainChat;

impl dio_llm::ChatModel for PlainChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new("（点头）".to_owned()))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "plain".into(),
            model: "e2e".into(),
        })
    }
}

/// The state LLM that proposes exactly one real change: it moves one character
/// to a different scene.
///
/// A `SceneEvent` would be the "something happened" answer that costs nothing
/// to apply (`apply_state_changes` returns early on it), which makes it the
/// perfect negative case — see the no-change test below. A position change is
/// the positive case, because it has an effect the store can be asked about
/// directly.
struct MovingStateLlm {
    a: String,
    /// `Some(move)` when the evaluation should propose a change.
    move_to: Option<String>,
}

impl dio_app::state_llm::StateLlm for MovingStateLlm {
    fn evaluate_state(
        &self,
        _observer: &CharacterId,
        _characters: &[(
            CharacterId,
            dio_core::CharacterCard,
            dio_core::session::position::HealthStatus,
            String,
        )],
        _visible_turns: &[String],
    ) -> Result<Vec<dio_app::state_llm::StateChange>, dio_app::state_llm::StateError> {
        let Some(scene) = self.move_to.clone() else {
            // A scene event is a proposal that changes no character, which is
            // exactly the "the settlement ran and applied nothing" case.
            return Ok(vec![dio_app::state_llm::StateChange::SceneEvent {
                description: "远处有钟声。".to_owned(),
                affected: Vec::new(),
            }]);
        };
        Ok(vec![dio_app::state_llm::StateChange::SetPosition {
            character: CharacterId::try_new(&self.a).expect("a valid character id"),
            realm: "长安".to_owned(),
            zone: "酒馆".to_owned(),
            scene,
            detail: None,
        }])
    }

    fn confirm_state_change(
        &self,
        _change: &dio_app::state_llm::StateChange,
    ) -> Result<bool, dio_app::state_llm::StateError> {
        Ok(true)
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

type CastMember = (
    dio_core::session::CharacterId,
    dio_core::character_card::CharacterCard,
    dio_core::session::position::CharacterPosition,
    dio_core::session::position::HealthStatus,
);

/// The roster `run_chat_multi_char` binds: two characters in the same scene.
///
/// A shared scene rather than a split one. Nothing here filters a view, and a
/// split scene would only make the transcript harder to reason about — both
/// characters are in the same room so the position move is a move *out* of it.
fn roster(f: &Fixture) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    [
        (f.a.as_str(), "长安", "大厅"),
        (f.b.as_str(), "长安", "大厅"),
    ]
    .iter()
    .map(|(id, realm, scene)| {
        let id = CharacterId::new(*id);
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

/// Play `script` with a state LLM that proposes `move_to` (or nothing).
///
/// `state_settlement_wait` is shortened so a test does not wait out the
/// production five-minute barrier. The ordering guarantee is unaffected: a
/// shorter deadline defers the wait to the next round, it does not skip the
/// state.
fn play(f: &Fixture, script: &str, session: &str, move_to: Option<&str>) -> String {
    let members = roster(f);
    let mut out: Vec<u8> = Vec::new();
    let llm = MovingStateLlm {
        a: f.a.clone(),
        move_to: move_to.map(str::to_owned),
    };
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(500),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    let args = ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        session.to_owned(),
        "--characters".to_owned(),
        format!("{}@长安:酒馆:大厅,{}@长安:酒馆:大厅", f.a, f.b),
        //  结算每轮都要跑：这里验证的是「结算跑了之后记下了什么」，
        //  不是「静默几轮才触发」。显式钉住 0，生产阈值
        //  （STATE_LLM_QUIET_ROUNDS）以后怎么调都不会让这里变红。
        "--state-quiet-rounds".to_owned(),
        "0".to_owned(),
    ])
    .expect("args parse");
    let _turns = run_chat_multi_char(
        &args,
        &settings,
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &PlainChat,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        Some(Box::new(llm)),
        members,
    );
    String::from_utf8(out).expect("utf-8")
}

/// The ruler as the store answers it, after a conversation has run.
fn ruler(f: &Fixture, session: &str) -> dio_store::sqlite::StoryRulerRead {
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens");
    store.story_ruler(&dio_core::session::SessionId::new(session))
}

#[test]
fn a_state_change_that_moves_a_character_leaves_a_settlement_behind() {
    // The whole contract in one sentence: the world changed, and the ruler can
    // be asked where it last changed.
    //
    // Before it, the state lane moved the character and stored nothing, so the
    // header said "no settlement yet" over a session that had settled on its
    // first round — every reader of that line would conclude the state lane
    // had never once fired.
    let f = fixture();
    let out = play(
        &f,
        "（他往后院走）\n/quit\n",
        "e2e_settlement_moved",
        Some("后院"),
    );

    let ruler = ruler(&f, "e2e_settlement_moved");
    let last = ruler.last_settlement.unwrap_or_else(|| {
        panic!("the state LLM moved a character, but the ruler records no settlement — the header reads \"no settlement yet\" forever: {out}")
    });

    // The round the settlement is recorded against is the round it *closed*.
    // `current_round_index` reports the round in progress — completed rounds
    // plus one — so the writer subtracts one to name the round that just
    // ended. Recording it unsubtracted would stamp every settlement with the
    // round that had only just begun.
    assert_eq!(
        last.round_index, 1,
        "the settlement must name the round it closed: {last:?}"
    );

    // The anchor is a user turn — the settlement happens after the user's
    // line, not in a character's reply.
    use dio_core::transcript::TranscriptStore;
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens");
    let turns = store
        .recent_turns(
            &dio_core::session::SessionId::new("e2e_settlement_moved"),
            100,
        )
        .expect("turns read");
    let anchor = turns
        .iter()
        .find(|t| t.id.as_str() == last.turn_id)
        .unwrap_or_else(|| panic!("the settlement names {last:?}, which is not a turn here"));
    assert_eq!(
        anchor.kind,
        dio_core::memory::SourceType::UserMessage,
        "a settlement is anchored to the user line it follows, not to a reply: {last:?}"
    );
}

#[test]
fn the_settlement_names_a_turn_that_really_exists_in_the_session() {
    // The pairing, not the counting.
    //
    // A settlement recorded with a synthesised or transposed turn id reads
    // exactly like a right one: three fields, plausible values, and the header
    // happy. The only assertion that can tell them apart is this one — that
    // the id points at a row that was actually written in this session.
    let f = fixture();
    play(
        &f,
        "往后退一步。\n/quit\n",
        "e2e_settlement_pairing",
        Some("后院"),
    );

    let ruler = ruler(&f, "e2e_settlement_pairing");
    let last = ruler.last_settlement.expect("a settlement was recorded");
    assert!(
        !last.turn_id.is_empty(),
        "a settlement with no anchor turn records nothing a reader can follow back"
    );
    assert!(
        last.at_ms > 0,
        "`at_ms` is what \"N days ago\" is derived from: {last:?}"
    );

    use dio_core::transcript::TranscriptStore;
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens");
    let ids: Vec<String> = store
        .recent_turns(
            &dio_core::session::SessionId::new("e2e_settlement_pairing"),
            100,
        )
        .expect("turns read")
        .into_iter()
        .map(|t| t.id.as_str().to_string())
        .collect();
    assert!(
        ids.contains(&last.turn_id),
        "settlement anchored to {last:?}, which is not a turn in this session ({ids:?})"
    );
}

#[test]
fn a_settlement_that_applied_nothing_records_no_settlement() {
    // The other half of the contract, and the one that keeps the field honest.
    //
    // "Last settlement" has to mean "last time the world changed", not "last
    // time the evaluation ran". A session whose state LLM looks, finds
    // nothing, and shrugs has not settled anything, and a ruler that reported
    // it as settled would be telling the user the story advanced when it did
    // not move.
    //
    // `SceneEvent` is the exact shape for this: the state LLM genuinely
    // proposed something, the proposal is real, and `apply_state_changes`
    // applies none of it.
    let f = fixture();
    let out = play(
        &f,
        "（窗外有钟声）\n/quit\n",
        "e2e_settlement_nochange",
        None,
    );

    assert!(
        out.contains("世界正在变化"),
        "the settlement pass must actually have run, or this test proves nothing: {out}"
    );

    // The note must carry the `@note` prefix. Without it the Tauri reader treats
    // the line as a continuation of the character's reply and appends it to
    // their speech — which is exactly what the owner saw in the screenshot.
    assert!(
        out.lines()
            .any(|line| line.trim() == "@note …世界正在变化..."),
        "the runtime note must be a protocol line: {out}"
    );

    // 问题 3：这条结算**落地**了（StateEvaluated —— applied 0 也算落地：
    // 判定本身完成了），所以开头那行必须跟着一条结束信号 —— 前端收到就
    // 把「世界正在变化」那条记录删掉，信号自己不显示。
    assert!(
        out.lines()
            .any(|line| line.trim() == "@note …世界正在变化...（已结算）"),
        "a landing settlement must emit the end signal that removes the note: {out}"
    );

    let ruler = ruler(&f, "e2e_settlement_nochange");
    assert_eq!(
        ruler.last_settlement, None,
        "a settlement that changed nothing was recorded as a settlement"
    );
}

#[test]
fn a_round_that_never_settles_leaves_the_ruler_absent() {
    // The control: no state LLM at all.
    //
    // Without this, the three tests above would also pass if the row were
    // written by something unrelated to the settlement — the routing command
    // path, the transcript write, anything that runs in every round. The
    // ruler staying empty here is what pins the writer to the settlement and
    // the settlement alone.
    let f = fixture();
    let members = roster(&f);
    let mut out: Vec<u8> = Vec::new();
    let args = ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        "e2e_settlement_nostate".to_owned(),
        "--characters".to_owned(),
        format!("{}@长安:酒馆:大厅,{}@长安:酒馆:大厅", f.a, f.b),
        //  和上面同样钉住 0：结算本该这一轮就到期，标尺仍然空着，
        //  才证明是「没有状态通道」挡住了它，而不是静默轮数还没攒够。
        "--state-quiet-rounds".to_owned(),
        "0".to_owned(),
    ])
    .expect("args parse");
    let _turns = run_chat_multi_char(
        &args,
        &dio_app::Settings::default(),
        &mut PipedLines::new("（说话）\n/quit\n".as_bytes()),
        &mut out,
        &PlainChat,
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None,
        // No state lane: nothing can settle, so nothing may be recorded.
        None,
        members,
    );

    let ruler = ruler(&f, "e2e_settlement_nostate");
    assert_eq!(
        ruler.last_settlement, None,
        "a round with no settlement pass recorded a settlement"
    );
}
