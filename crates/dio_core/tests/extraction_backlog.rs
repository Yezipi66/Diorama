//! The backlog: given a transcript and a watermark, which turns still owe a
//! memory, and is it time to go and get them?
//!
//! The unit tests next to [`dio_core::memory::extraction`] pin the arithmetic.
//! What this file pins is the join — a real [`TranscriptStore`] on one side, a
//! real [`CharacterMemoryRepository`] on the other, and the round trip through
//! a restart in between. That join is where the interesting failures live: an
//! off-by-one at the boundary turn re-reads the same turn for ever, and a
//! watermark that does not survive a reopen re-reads the whole conversation.
//!
//! It also carries the honest name for something that is **not** right yet: see
//! `visible_turns_today_hands_back_every_turn_including_ones_the_character_was_absent_for`.

use dio_core::memory::extraction::{arrears, visible_turns, ExtractionPass, TurnSeq};
use dio_core::memory::{
    BatchIdempotencyKey, CharacterMemoryRepository, CharacterMemoryScope,
    InMemoryCharacterMemoryRepository, MemoryContent, RawProposal, RecorderBatchInput, SourceRef,
    SourceType,
};
use dio_core::session::{CharacterId, OutputAttemptId, SessionId};
use dio_core::transcript::{InMemoryTranscript, NewTurn, TranscriptStore, TurnRecord};
use std::collections::{BTreeMap, BTreeSet};

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn su_wan() -> CharacterId {
    CharacterId::new("char_00000002")
}

fn lin_yue() -> CharacterId {
    CharacterId::new("char_00000003")
}

fn target() -> CharacterMemoryScope {
    CharacterMemoryScope::new(SessionId::new("s1"), su_wan())
}

fn user_says(store: &mut InMemoryTranscript, body: &str) {
    say(store, user(), SourceType::UserMessage, body);
}

fn su_wan_says(store: &mut InMemoryTranscript, body: &str) {
    say(store, su_wan(), SourceType::CharacterMessage, body);
}

fn lin_yue_says(store: &mut InMemoryTranscript, body: &str) {
    say(store, lin_yue(), SourceType::CharacterMessage, body);
}

/// Append one turn of `s1`, refusing to paper over a malformed one.
///
/// `NewTurn::new` is fallible, and the first cut of this file dropped the
/// `Result` straight into `append_turn`. Nothing here may construct a turn and
/// quietly carry on: a test fixture that swallows a rejected turn measures a
/// transcript shorter than the one it thinks it built, and every arrears count
/// below it would be off by exactly the turns that never landed.
fn say(store: &mut InMemoryTranscript, speaker: CharacterId, kind: SourceType, body: &str) {
    let built = NewTurn::new(SessionId::new("s1"), speaker, kind, body);
    let turn = built.expect("test turns are well-formed");
    store.append_turn(turn).unwrap();
}

/// Every turn of `s1`, oldest-first.
fn all_turns(store: &InMemoryTranscript) -> Vec<TurnRecord> {
    store
        .recent_turns(&SessionId::new("s1"), usize::MAX)
        .unwrap()
}

fn source(attempt: &str) -> SourceRef {
    SourceRef::new(
        SessionId::new("s1"),
        OutputAttemptId::new(attempt),
        su_wan(),
    )
}

/// A batch whose one source is knowledge-visible to Su Wan.
fn batch(key: &str, src: SourceRef) -> RecorderBatchInput {
    let mut sources = BTreeSet::new();
    sources.insert(src.clone());
    let mut visibility = BTreeMap::new();
    visibility.insert(src, BTreeSet::from([su_wan()]));
    RecorderBatchInput::new(BatchIdempotencyKey::new(key), sources, visibility)
}

#[test]
fn a_conversation_nobody_has_extracted_owes_all_of_it() {
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "你还记得那条河吗");
    su_wan_says(&mut store, "记得。");
    let owed = arrears(&all_turns(&store), None);
    assert_eq!(owed.total_turns, 2);
    assert_eq!(owed.user_turns, 1);
    assert_eq!(owed.through, Some(TurnSeq::new(2)));
    assert!(owed.is_owed());
    assert!(owed.is_due(), "gate removed: is_due always returns true");
}

#[test]
fn a_committed_pass_clears_the_backlog_and_the_boundary_turn_is_not_re_read() {
    // The off-by-one that matters: the turn *at* the watermark has been
    // extracted. If `<=` were `<`, that turn would be re-read on every pass
    // for the rest of the session and the same memory proposed again and again.
    let mut store = InMemoryTranscript::new();
    let mut repo = InMemoryCharacterMemoryRepository::new();
    for i in 0..3 {
        user_says(&mut store, &format!("第 {i} 句"));
        su_wan_says(&mut store, "嗯。");
    }
    let turns = all_turns(&store);
    let owed = arrears(&turns, None);
    let through = owed.through.expect("six turns were recorded");
    assert_eq!(through, TurnSeq::new(6));

    let src = source("A-1");
    let pass = ExtractionPass::new(
        target(),
        through,
        batch("extract/1:s1:char_00000002:0:6", src.clone()),
        vec![RawProposal::new(
            su_wan(),
            MemoryContent::new("他问了三次同一件事", 1),
            vec![src],
        )],
    );
    let receipt = repo.record_extraction(pass).unwrap();
    assert_eq!(receipt.watermark, through);

    let mark = repo.extraction_watermark(&target()).unwrap();
    assert_eq!(mark, Some(through));
    let after = arrears(&turns, mark);
    assert_eq!(after.total_turns, 0, "the boundary turn is done, not owed");
    assert_eq!(after.user_turns, 0);
    assert_eq!(after.through, None);
    assert!(!after.is_owed());
}

#[test]
fn only_the_turns_spoken_since_the_watermark_are_owed() {
    let mut store = InMemoryTranscript::new();
    let mut repo = InMemoryCharacterMemoryRepository::new();
    for i in 0..3 {
        user_says(&mut store, &format!("第 {i} 句"));
        su_wan_says(&mut store, "嗯。");
    }
    let src = source("A-1");
    repo.record_extraction(ExtractionPass::new(
        target(),
        TurnSeq::new(6),
        batch("k1", src),
        Vec::new(),
    ))
    .unwrap();

    user_says(&mut store, "还有一件事");
    su_wan_says(&mut store, "你说。");
    user_says(&mut store, "算了。");

    let mark = repo.extraction_watermark(&target()).unwrap();
    let owed = arrears(&all_turns(&store), mark);
    assert_eq!(owed.total_turns, 3, "the six already-read turns stay read");
    assert_eq!(owed.user_turns, 2);
    assert_eq!(owed.through, Some(TurnSeq::new(9)));
}

#[test]
fn a_character_who_joins_late_owes_the_conversation_that_happened_before_it() {
    // Two scopes, one transcript. Su Wan is caught up; Lin Yue has no watermark
    // at all, and "no watermark" must mean "owes everything" rather than
    // "nothing to do". The alternative silently gives a newly-added character
    // amnesia about the scene it walked into.
    let mut store = InMemoryTranscript::new();
    let mut repo = InMemoryCharacterMemoryRepository::new();
    for i in 0..3 {
        user_says(&mut store, &format!("第 {i} 句"));
        su_wan_says(&mut store, "嗯。");
    }
    let src = source("A-1");
    repo.record_extraction(ExtractionPass::new(
        target(),
        TurnSeq::new(6),
        batch("k1", src),
        Vec::new(),
    ))
    .unwrap();

    let turns = all_turns(&store);
    let late = CharacterMemoryScope::new(SessionId::new("s1"), lin_yue());
    let late_mark = repo.extraction_watermark(&late).unwrap();
    assert_eq!(late_mark, None);
    assert_eq!(arrears(&turns, late_mark).total_turns, 6);
    assert_eq!(
        arrears(&turns, repo.extraction_watermark(&target()).unwrap()).total_turns,
        0
    );
}

#[test]
fn visible_turns_filters_turns_from_another_scene() {
    // feat/llm-tools Phase 1: memory is what the character *experienced*.
    // Su Wan and Lin Yue are in different scenes; Lin Yue's turns must not
    // reach Su Wan's extraction, and vice versa.
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "别告诉苏晚");
    su_wan_says(&mut store, "我什么都没听见。");
    lin_yue_says(&mut store, "（在隔壁房间低声说）计划继续。");
    let turns = all_turns(&store);

    let mut positions = std::collections::HashMap::new();
    positions.insert(
        su_wan(),
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_a"),
    );
    positions.insert(
        lin_yue(),
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_b"),
    );

    // Su Wan sees the user turn and her own turn, NOT Lin Yue's.
    let su_visible = visible_turns(&su_wan(), &turns, &positions);
    assert_eq!(su_visible.len(), 2, "user + own turn only");
    assert!(su_visible.iter().all(|t| t.speaker != lin_yue()));

    // Lin Yue sees the user turn and her own turn, NOT Su Wan's.
    let lin_visible = visible_turns(&lin_yue(), &turns, &positions);
    assert_eq!(lin_visible.len(), 2);
    assert!(lin_visible.iter().all(|t| t.speaker != su_wan()));
}

#[test]
fn visible_turns_keeps_same_scene_turns() {
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "大家都在。");
    su_wan_says(&mut store, "嗯。");
    lin_yue_says(&mut store, "好。");
    let turns = all_turns(&store);

    let mut positions = std::collections::HashMap::new();
    let scene = dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_a");
    positions.insert(su_wan(), scene.clone());
    positions.insert(lin_yue(), scene);

    assert_eq!(visible_turns(&su_wan(), &turns, &positions).len(), 3);
    assert_eq!(visible_turns(&lin_yue(), &turns, &positions).len(), 3);
}

#[test]
fn visible_turns_user_input_is_always_visible() {
    // Even a character alone in a far scene hears the user (the narrator).
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "旁白声音回荡。");
    lin_yue_says(&mut store, "（在很远的地方）嗯？");
    let turns = all_turns(&store);

    let mut positions = std::collections::HashMap::new();
    positions.insert(
        su_wan(),
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_a"),
    );
    positions.insert(
        lin_yue(),
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_b"),
    );

    let visible = visible_turns(&su_wan(), &turns, &positions);
    assert_eq!(visible.len(), 1, "only the user turn");
    assert!(visible[0].speaker.is_user());
}

#[test]
fn visible_turns_keeps_its_own_words_when_nobody_can_be_placed() {
    //  没有位置 = 说不出谁在场。记忆那一头从 步骤 3 起跟提示词那一头用同一条
    //  判据（`is_audible`），所以"取不到位置"不再是"当作在场"（fail-open）。
    //
    //  两条豁免在这里就是全部：**用户的话**和**它自己说过的话**。单角色会话
    //  ——从没被地图放过的那个常见情形——因此不受影响：它的世界里只有这两类
    //  轮次，全部照旧可提取。被拿掉的只有一件事：把另一个角色的话记成自己听
    //  见过的。
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "别告诉苏晚");
    su_wan_says(&mut store, "我什么都没听见。");
    lin_yue_says(&mut store, "（在不知道哪个房间）计划继续。");
    let turns = all_turns(&store);

    let empty = std::collections::HashMap::new();
    let su_visible = visible_turns(&su_wan(), &turns, &empty);
    assert_eq!(su_visible.len(), 2, "user + own turn, and nothing else");
    assert!(su_visible.iter().all(|t| t.speaker != lin_yue()));
    assert_eq!(
        visible_turns(&lin_yue(), &turns, &empty).len(),
        2,
        "the same rule on the other side"
    );

    //  观察者站得出位置、说话人站不出：那位说话人不算被这个人看见过。
    let mut partial = std::collections::HashMap::new();
    partial.insert(
        su_wan(),
        dio_core::session::position::CharacterPosition::new("realm", "zone", "scene_a"),
    );
    assert_eq!(
        visible_turns(&su_wan(), &turns, &partial).len(),
        2,
        "an unplaced speaker is absence, not presence"
    );
}

#[test]
fn a_single_character_session_extracts_everything_it_heard() {
    //  这一步收紧之后，最容易受伤的是单角色会话：它没有名册、没有地图，两个
    //  角色里只有一个。它说过的话和用户说过的话必须**全部**仍然可提取，否则
    //  「停止谎报未知位置」就变成了「让角色忘掉自己的对话」。
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "今天风很大。");
    su_wan_says(&mut store, "是，檐下的铃一直响。");
    user_says(&mut store, "你在做什么？");
    su_wan_says(&mut store, "在补一张网。");
    let turns = all_turns(&store);

    //  没有位置行，和有一条三级皆空的位置行 —— 两种"不知道"，同一答案。
    let empty = std::collections::HashMap::new();
    assert_eq!(visible_turns(&su_wan(), &turns, &empty).len(), turns.len());
    let unplaced = std::collections::HashMap::from([(
        su_wan(),
        dio_core::session::position::CharacterPosition::new("", "", ""),
    )]);
    assert_eq!(
        visible_turns(&su_wan(), &turns, &unplaced).len(),
        turns.len(),
        "a row that stores no place is still no place, and still its own words"
    );
}
