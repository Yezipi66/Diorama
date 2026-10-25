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
    }
}

fn turn(speaker: TurnSpeaker, text: &str) -> ConversationTurn {
    ConversationTurn {
        speaker,
        text: text.to_owned(),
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
    let input = input_with(turns);
    let nodes = flatten_with_positions(
        &input,
        Some(&trade()),
        Some(&speaker_positions),
        Some(&ghost()),
    )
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
