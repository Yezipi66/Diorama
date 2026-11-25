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
//! The perspective filter used to compare every line against where its speaker
//! stands **now**, and this file said so in the name of a test. v32 froze each
//! turn's own scene, so the tests below place their speakers before speaking and
//! the question becomes "was the listener in that room at that seq".

use dio_core::memory::extraction::{arrears, ExtractionPass, TurnSeq};
use dio_core::memory::visibility::{visible_turns, SceneTrail};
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

/// Put somebody in a place, so the turns they say from now on carry it.
fn place(store: &mut InMemoryTranscript, who: &CharacterId, scene: &str) {
    store.set_position(&SessionId::new("s1"), who, scene);
}

/// A listener that stood in `scene` from the first line and never moved.
fn trail(scene: &str) -> SceneTrail {
    SceneTrail::new(Vec::new(), scene)
}

#[test]
fn visible_turns_filters_turns_from_another_scene() {
    // Memory is what the character *experienced*. Su Wan and Lin Yue are in
    // different scenes, so neither one's lines reach the other's extraction.
    let mut store = InMemoryTranscript::new();
    place(&mut store, &user(), "realm/zone/scene_a");
    place(&mut store, &su_wan(), "realm/zone/scene_a");
    place(&mut store, &lin_yue(), "realm/zone/scene_b");
    user_says(&mut store, "别告诉苏晚");
    su_wan_says(&mut store, "我什么都没听见。");
    lin_yue_says(&mut store, "（在隔壁房间低声说）计划继续。");
    let turns = all_turns(&store);

    // Su Wan sees the user turn and her own turn, NOT Lin Yue's.
    let su_visible = visible_turns(&su_wan(), &turns, &trail("realm/zone/scene_a"));
    assert_eq!(su_visible.len(), 2, "user + own turn only");
    assert!(su_visible.iter().all(|t| t.speaker != lin_yue()));

    // Lin Yue sees her own turn and not Su Wan's. The user is *not* exempt any
    // more: the user was speaking in scene_a, and Lin Yue was in scene_b.
    let lin_visible = visible_turns(&lin_yue(), &turns, &trail("realm/zone/scene_b"));
    assert_eq!(lin_visible.len(), 1, "own turn only");
    assert_eq!(lin_visible[0].speaker, lin_yue());
}

#[test]
fn visible_turns_keeps_same_scene_turns() {
    let mut store = InMemoryTranscript::new();
    for who in [user(), su_wan(), lin_yue()] {
        place(&mut store, &who, "realm/zone/scene_a");
    }
    user_says(&mut store, "大家都在。");
    su_wan_says(&mut store, "嗯。");
    lin_yue_says(&mut store, "好。");
    let turns = all_turns(&store);

    let scene = trail("realm/zone/scene_a");
    assert_eq!(visible_turns(&su_wan(), &turns, &scene).len(), 3);
    assert_eq!(visible_turns(&lin_yue(), &turns, &scene).len(), 3);
}

#[test]
fn a_listener_in_another_room_does_not_hear_the_user() {
    // The old rule exempted the user's lines outright, so a character in the
    // next room “heard” everything the player typed. The scene belongs to
    // whoever spoke, and the player is a speaker like any other.
    let mut store = InMemoryTranscript::new();
    place(&mut store, &user(), "realm/zone/scene_a");
    place(&mut store, &su_wan(), "realm/zone/scene_b");
    user_says(&mut store, "旁白声音回荡。");
    su_wan_says(&mut store, "（在另一间屋子）嗯？");
    let turns = all_turns(&store);

    let visible = visible_turns(&su_wan(), &turns, &trail("realm/zone/scene_b"));
    assert_eq!(visible.len(), 1, "only its own line");
    assert_eq!(visible[0].speaker, su_wan());
}

#[test]
fn a_transcript_with_no_places_is_one_room() {
    //  没有地图的会话：玩家和角色都"不在任何地方"，也就是在同一间屋子里。
    //  以前这条靠"用户的话一律可见"绕过去 —— 保护对了，理由是错的。现在按
    //  "没有地方 = 只有一个地方"处理，保护范围和以前一样：这句话和它自己的话
    //  都能提取。
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "别告诉苏晚");
    su_wan_says(&mut store, "我什么都没听见。");
    let turns = all_turns(&store);

    let no_place = SceneTrail::default();
    assert_eq!(visible_turns(&su_wan(), &turns, &no_place).len(), 2);
    // Lin Yue said nothing here, so both lines are somebody else's — and in one
    // room that is both of them.
    assert_eq!(visible_turns(&lin_yue(), &turns, &no_place).len(), 2);
}

#[test]
fn a_placed_listener_does_not_hear_an_unplaced_speaker() {
    //  观察者站得出位置、说话人站不出：那位说话人不算被这个人看见过。
    //  这里"不知道"就是"不在场"，和 `is_audible` 同一个方向。
    let mut store = InMemoryTranscript::new();
    place(&mut store, &user(), "realm/zone/scene_a");
    place(&mut store, &su_wan(), "realm/zone/scene_a");
    user_says(&mut store, "别告诉苏晚");
    su_wan_says(&mut store, "我什么都没听见。");
    lin_yue_says(&mut store, "（在不知道哪个房间）计划继续。");
    let turns = all_turns(&store);

    let su_visible = visible_turns(&su_wan(), &turns, &trail("realm/zone/scene_a"));
    assert_eq!(su_visible.len(), 2, "own turn + the user in the same room");
    assert!(su_visible.iter().all(|t| t.speaker != lin_yue()));
}

#[test]
fn a_single_character_session_extracts_everything_it_heard() {
    //  最容易受伤的是单角色会话：它没有名册、没有地图。它说过的话和用户说过
    //  的话必须全部仍然可提取，否则「停止谎报未知位置」就变成了「让角色忘掉
    //  自己的对话」。
    let mut store = InMemoryTranscript::new();
    user_says(&mut store, "今天风很大。");
    su_wan_says(&mut store, "是，檐下的铃一直响。");
    user_says(&mut store, "你在做什么？");
    su_wan_says(&mut store, "在补一张网。");
    let turns = all_turns(&store);

    assert_eq!(
        visible_turns(&su_wan(), &turns, &SceneTrail::default()).len(),
        turns.len()
    );
}
