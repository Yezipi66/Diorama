//! 对话窗口的两块：自己说的，和在场的别人说的。
//!
//! #45 的现场里，鬼差把别人说的「我是鬼差」和自己说的「我是收簿子的」混成
//! 一团，然后从那一团里推出了一个错的身份。分块治的就是这个：提示本身告诉
//! 它哪些话是它自己说的。
//!
//! 第三个作用同样是必须的：**它不在场时别人说的话，整段不出现**。不是删成
//! 只剩对白 —— 对白本身就是内容，留着它等于把不在场时听到的传言递给它，却
//! 把说话的场合拿掉。

use dio_core::composer::flatten_with_positions;
use dio_core::runtime_input::RuntimeInput;
use dio_core::scope::{ConversationScope, ConversationTurn, TurnSpeaker};
use dio_core::session::ids::CharacterId;
use dio_core::session::position::CharacterPosition;
use dio_core::axes::{Annotated, Compressibility, Priority};
use std::collections::HashMap;

fn ghost() -> CharacterId {
    CharacterId::new("char_00000003")
}

fn minstrel() -> CharacterId {
    CharacterId::new("char_00000004")
}

fn trade() -> CharacterPosition {
    CharacterPosition::new("冥界", "渡口", "石阶")
}

fn elsewhere() -> CharacterPosition {
    CharacterPosition::new("冥界", "渡口", "岸边")
}

/// A minimal input carrying just the conversation window.
///
/// Built as a struct, not from a fixture: `RuntimeInput`'s system scope has
/// four required `Annotated<String>` members and this test is about none of
/// them.
fn input_with(turns: Vec<ConversationTurn>) -> RuntimeInput {
    //  The axes must match the static table in `composer::static_annotation`,
    //  which is checked at flatten time — a mismatch is a hard error, not a
    //  warning, so the fixture has to spell them correctly.
    RuntimeInput {
        system: dio_core::scope::SystemScope {
            handshake_protocol: Annotated::new(
                "handshake".to_owned(),
                Priority::HeadP0,
                Compressibility::Forbidden,
            ),
            rp_system_contract: Annotated::new(
                "contract".to_owned(),
                Priority::HeadP0,
                Compressibility::Low,
            ),
            response_policy: Annotated::new(
                "policy".to_owned(),
                Priority::HeadP1,
                Compressibility::Low,
            ),
            output_format_contract: Annotated::new(
                "format".to_owned(),
                Priority::HeadP1,
                Compressibility::Forbidden,
            ),
        },
        world: None,
        scene: None,
        character: dio_core::scope::CharacterScope {
            character_id: ghost(),
            name: "鬼差".to_owned(),
            character_core: None,
            character_state: None,
            perception: None,
            character_memory_candidates: Vec::new(),
            cold_start_projection: None,
            role_world: None,
        },
        conversation: Some(ConversationScope {
            recent_context: Some(Annotated::new(
                turns,
                Priority::Low,
                Compressibility::Compressible,
            )),
            conversation_cue: None,
        }),
        user: dio_core::scope::UserScope {
            current_user_input: dio_core::scope::CurrentUserInput::new("（看着他们）"),
            user_persona: None,
        },
        runtime: None,
        generation_policy: None,
        tools: None,
        self_check: None,
    }
}

fn turn(speaker: TurnSpeaker, text: &str) -> ConversationTurn {
    ConversationTurn {
        speaker,
        text: text.to_owned(),
        scene: String::new(),
    }
}

/// A line with a recorded place — for the tests about telling "I said that in
/// the alley" from "I said that here".
fn turn_at(speaker: TurnSpeaker, text: &str, scene: &str) -> ConversationTurn {
    ConversationTurn {
        speaker,
        text: text.to_owned(),
        scene: scene.to_owned(),
    }
}

fn positions() -> HashMap<CharacterId, CharacterPosition> {
    let mut m = HashMap::new();
    m.insert(ghost(), trade());
    m.insert(minstrel(), trade());
    m
}

/// Render with the ghost as the observer.
fn render_for_ghost(turns: Vec<ConversationTurn>, speaker_positions: HashMap<CharacterId, CharacterPosition>) -> dio_core::render::RenderedInput {
    render_for_ghost_at(turns, speaker_positions, Some(&trade()))
}

/// The same render, but the observer's own position may be unknown — the shape
/// a session takes when the character it is assembling a prompt for has no row
/// that says where it stands.
fn render_for_ghost_at(
    turns: Vec<ConversationTurn>,
    speaker_positions: HashMap<CharacterId, CharacterPosition>,
    eye: Option<&CharacterPosition>,
) -> dio_core::render::RenderedInput {
    let input = input_with(turns);
    let nodes = flatten_with_positions(&input, eye, Some(&speaker_positions), Some(&ghost()))
        .expect("it flattens");
    dio_core::render::rendered_from_ordered(&nodes)
}

fn texts(rendered: &dio_core::render::RenderedInput) -> Vec<String> {
    rendered.segments.iter().map(|s| s.text.clone()).collect()
}

fn labels(rendered: &dio_core::render::RenderedInput) -> Vec<String> {
    rendered.segments.iter().map(|s| s.label.clone()).collect()
}

// ─── the two blocks ─────────────────────────────────────────────────────────

#[test]
fn what_i_said_and_what_others_said_are_two_blocks() {
    let r = render_for_ghost(
        vec![
            turn(
                TurnSpeaker::Character { id: ghost() },
                "这儿是渡口。我是收簿子的。",
            ),
            turn(
                TurnSpeaker::Character { id: minstrel() },
                "我，是这里的琴师。",
            ),
        ],
        positions(),
    );

    let labels = labels(&r);
    assert!(
        labels.iter().any(|l| l == "conversation.own_turns.header"),
        "there is a block for my own lines: {labels:?}"
    );
    assert!(
        labels.iter().any(|l| l == "conversation.other_turns.header"),
        "and a block for other people's: {labels:?}"
    );

    // Mine is mine, theirs is theirs — and they are not in the same block.
    let pairs: Vec<(String, String)> = r
        .segments
        .iter()
        .map(|s| (s.label.clone(), s.text.clone()))
        .collect();

    let own_line = pairs
        .iter()
        .find(|(l, _)| l.starts_with("conversation.own_turns["))
        .expect("my line is in the own block");
    let other_line = pairs
        .iter()
        .find(|(l, _)| l.starts_with("conversation.other_turns["))
        .expect("their line is in the other block");

    assert!(own_line.1.contains("我是收簿子的"), "{pairs:?}");
    assert!(other_line.1.contains("这里的琴师"), "{pairs:?}");

    // And the own block comes first: its header precedes theirs.
    let own_header = pairs
        .iter()
        .position(|(l, _)| l == "conversation.own_turns.header")
        .expect("the own header is there");
    let other_header = pairs
        .iter()
        .position(|(l, _)| l == "conversation.other_turns.header")
        .expect("the other header is there");
    assert!(
        own_header < other_header,
        "own before other: {labels:?}"
    );
}

#[test]
fn the_two_blocks_carry_headers_that_say_what_they_are() {
    let r = render_for_ghost(
        vec![
            turn(TurnSpeaker::Character { id: ghost() }, "我说的话"),
            turn(TurnSpeaker::Character { id: minstrel() }, "他说的话"),
        ],
        positions(),
    );

    let joined = texts(&r).join("\n");

    // 严肃的说法，不是比喻：告诉模型这段是什么，以及**别把别人的话当成
    // 自己的**。
    assert!(
        joined.contains("自己说过的话"),
        "the own block says what it is: {joined}"
    );
    assert!(
        joined.contains("别人说的"),
        "the other block says what it is: {joined}"
    );
    // 关键那一句：别人用第一人称谈身份，那也是他的话。
    assert!(
        joined.contains("第一人称"),
        "the other block warns about first-person claims: {joined}"
    );
}

// ─── the scene that is not mine ─────────────────────────────────────────────

#[test]
fn a_line_from_a_scene_i_am_not_in_does_not_appear_at_all() {
    let mut ps = positions();
    ps.insert(minstrel(), elsewhere());

    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: minstrel() },
            "SECRET（我从岸边说的话）",
        )],
        ps,
    );

    let joined = texts(&r).join("\n");
    assert!(
        !joined.contains("SECRET"),
        "a line said where I was not does not reach me: {joined}"
    );
    // 整段不给 —— 不是删剩对白。对白本身是内容。
    assert!(
        !joined.contains("我从岸边说的话"),
        "not even the dialogue survives: {joined}"
    );
}

#[test]
fn a_line_from_my_own_scene_does_appear() {
    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: minstrel() },
            "HERE（我和他在同一个石阶上）",
        )],
        positions(),
    );
    let joined = texts(&r).join("\n");
    assert!(joined.contains("HERE"), "{joined}");
}

/// 步骤 2 的泄漏通道：位置表里**没有**这个说话人。
///
/// 这不是假想的形状 —— 角色被删掉而它说过的行还在转录里、老数据没写过位置、
/// 一次会话的名单比转录短，都会走到这里。以前这一支是「原样给出」，于是说不
/// 出自己在哪的人反而对每个人都听得见，连上面那条「不在场就整段不给」都一起
/// 绕过了。现在取不到位置 = 不在场。
#[test]
fn a_speaker_nobody_can_place_does_not_appear_at_all() {
    let mut ps = HashMap::new();
    ps.insert(ghost(), trade()); // 只有我在；琴师的位置没人知道

    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: minstrel() },
            "SECRET（没人知道我在哪，所以谁都听得见我）",
        )],
        ps,
    );

    let joined = texts(&r).join("\n");
    assert!(
        !joined.contains("SECRET"),
        "an unplaceable speaker is not everyone's to hear: {joined}"
    );
}

/// 取不到位置的另一半：连**观察者自己**站在哪都说不出时，它自己的话和用户的
/// 话仍然要在，别人的话一句不给。
///
/// 这两支不依赖位置：把它们也一起丢掉，等于让一个角色忘掉自己说过的话、再把
/// 跟它说话的人当成陌生人 —— 那是用一个泄漏换了另一个谎。而别人的话不能给：
/// 我们不知道观察者站在哪，就没有任何一间场景是它「在」的，而把整间场景的话
/// 都算给它，正是这一步要关掉的那道口子。
#[test]
fn my_own_words_and_the_users_stay_when_i_cannot_be_placed() {
    let r = render_for_ghost_at(
        vec![
            turn(TurnSpeaker::Character { id: ghost() }, "MINE（我说的话）"),
            turn(TurnSpeaker::User { id: ghost() }, "USER（用户说的话）"),
            turn(TurnSpeaker::Character { id: minstrel() }, "OTHER（别人说的话）"),
        ],
        positions(),
        None,
    );

    let joined = texts(&r).join("\n");
    assert!(joined.contains("MINE"), "my own lines are mine to keep: {joined}");
    assert!(joined.contains("USER"), "the user is present: {joined}");
    assert!(
        !joined.contains("OTHER"),
        "an observer nobody can place hears nobody else: {joined}"
    );
}

#[test]
fn the_users_words_belong_to_the_others_block() {
    let user = CharacterId::new("user_00000002");
    let r = render_for_ghost(
        vec![
            turn(TurnSpeaker::Character { id: ghost() }, "我说的"),
            // 用户句：没有 speaker 位置，也没有场景可比 —— 用户就在场。
            turn(TurnSpeaker::User { id: user }, "用户说的"),
        ],
        positions(),
    );

    let labels = labels(&r);
    let other_index = labels
        .iter()
        .position(|l| l.starts_with("conversation.other_turns["))
        .expect("the user's line is in the others block");
    let texts = texts(&r);
    assert!(texts[other_index].contains("用户说的"), "{texts:?}");
}

// ─── without an observer, nothing changes ───────────────────────────────────

#[test]
fn without_an_observer_the_window_stays_one_flat_list() {
    let input = input_with(vec![
        turn(TurnSpeaker::Character { id: ghost() }, "一句"),
        turn(TurnSpeaker::Character { id: minstrel() }, "另一句"),
    ]);
    let nodes = flatten_with_positions(&input, None, None, None).expect("it flattens");
    let r = dio_core::render::rendered_from_ordered(&nodes);

    let labels = labels(&r);
    assert!(
        labels.iter().any(|l| l == "conversation.recent_context[0]"),
        "the old shape is kept for callers with no perspective: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l.contains("own_turns")),
        "and it is not split: {labels:?}"
    );
}

// ─── where a line was said ──────────────────────────────────────────────────
//
// 自己的话按「说话人就是观察者」整条放行，与它当时站在哪无关，所以这一块里
// 可能混着几个地点的句子。段头只在换地方时插一次；`Position:` 行说的是「现在
// 在哪」，回答不了「这句是刚才在这里说的，还是上个月在别处说的」。

#[test]
fn a_line_from_another_room_is_stamped_with_that_room() {
    let r = render_for_ghost(
        vec![
            turn_at(TurnSpeaker::Character { id: ghost() }, "我在岸边说的。", "冥界/渡口/岸边"),
            turn_at(TurnSpeaker::Character { id: ghost() }, "我在石阶说的。", "冥界/渡口/石阶"),
        ],
        positions(),
    );

    let labels = labels(&r);
    assert!(
        labels.iter().any(|l| l == "conversation.own_turns.scene[0]"),
        "the first line was said elsewhere, so it carries a stamp: {labels:?}"
    );
    let stamp = texts(&r)
        .into_iter()
        .find(|t| t.contains("冥界/渡口/岸边"))
        .expect("the stamp names the room the line was said in");
    assert_eq!(stamp, "（以下是在 冥界/渡口/岸边 说的）");
}

#[test]
fn a_line_said_here_carries_no_stamp() {
    let r = render_for_ghost(
        vec![
            turn_at(TurnSpeaker::Character { id: ghost() }, "我在石阶说的。", "冥界/渡口/石阶"),
            turn_at(TurnSpeaker::Character { id: ghost() }, "还是石阶。", "冥界/渡口/石阶"),
        ],
        positions(),
    );

    let labels = labels(&r);
    assert!(
        !labels.iter().any(|l| l.contains("own_turns.scene[")),
        "the observer is standing here, so nothing needs saying: {labels:?}"
    );
}

/// 「别人说的话」那一块的地名。
///
/// 观察者站在石阶，琴师**现在**也站在石阶 —— `is_audible` 只问现在，所以
/// 两句都会进 `other_turns`。但两句话是在两个地方说过的，两处都要标：不标
/// 第一处，模型读到的是「他刚才在这儿说的」；不标第二处，第二句会被读成还在
/// 桥头。
#[test]
fn another_persons_line_from_a_third_room_is_stamped_too() {
    let r = render_for_ghost(
        vec![
            turn_at(
                TurnSpeaker::Character { id: minstrel() },
                "我在桥头说的。",
                "冥界/忘川/桥头",
            ),
            turn_at(
                TurnSpeaker::Character { id: minstrel() },
                "我在这儿说的。",
                "冥界/渡口/石阶",
            ),
        ],
        positions(),
    );

    let pairs: Vec<(String, String)> = r
        .segments
        .iter()
        .map(|s| (s.label.clone(), s.text.clone()))
        .collect();
    let at = |want: &str| {
        pairs
            .iter()
            .position(|(label, _)| label.as_str() == want)
    };

    let header = at("conversation.other_turns.header").expect("the block has a header");
    let stamp = at("conversation.other_turns.scene[0]").expect("the far line is stamped");
    assert!(
        header < stamp,
        "the stamp belongs inside the block, below its header: {pairs:?}"
    );
    assert_eq!(pairs[stamp].1, "（以下是在 冥界/忘川/桥头 说的）");
    //  回到观察者所在的这间屋子，照样要标一次。段头不是「这里不是你现在
    //  站的地方」的通知，是**换场**的分界：上一句刚说了桥头，这一句不标，
    //  读下去就是「他还在桥头说的」。
    let back = at("conversation.other_turns.scene[1]")
        .expect("coming back is a move like any other");
    assert_eq!(pairs[back].1, "（以下是在 冥界/渡口/石阶 说的）");
}

#[test]
fn an_unrecorded_place_is_not_stamped() {
    // Empty is "nobody recorded a place", not "somewhere else". Writing
    // 「（以下是在  说的话）」 would be a sentence the model reads as fact.
    let r = render_for_ghost(
        vec![turn(TurnSpeaker::Character { id: ghost() }, "我在一个没记下来的地方说的。")],
        positions(),
    );

    let labels = labels(&r);
    assert!(
        !labels.iter().any(|l| l.contains("own_turns.scene[")),
        "an unknown place gets no stamp: {labels:?}"
    );
    let all = texts(&r).join("\n");
    assert!(
        !all.contains("（以下是在"),
        "no half-built sentence anywhere: {all}"
    );
}

#[test]
fn coming_back_here_after_another_room_is_stamped_again() {
    // A → B → A is two moves, so two stamps. Stamping only the lines that
    // differ from "here" would silently claim the third line was said here all
    // along, and the trajectory would be unrecoverable.
    let r = render_for_ghost(
        vec![
            turn_at(TurnSpeaker::Character { id: ghost() }, "岸边一。", "冥界/渡口/岸边"),
            turn_at(TurnSpeaker::Character { id: ghost() }, "石阶一。", "冥界/渡口/石阶"),
        ],
        positions(),
    );

    let stamps: Vec<String> = texts(&r)
        .into_iter()
        .filter(|t| t.starts_with("（以下是在"))
        .collect();
    assert_eq!(
        stamps,
        vec![
            "（以下是在 冥界/渡口/岸边 说的）".to_string(),
            "（以下是在 冥界/渡口/石阶 说的）".to_string(),
        ],
        "one stamp per move, including the way back"
    );
}
