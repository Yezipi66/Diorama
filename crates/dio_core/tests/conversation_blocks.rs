//! 对话区：一条按时间排列的列表。
//!
//! #45 的现场里，鬼差把别人说的「我是鬼差」和自己说的「我是收簿子的」混成
//! 一团，然后从那一团里推出了一个错的身份。分块治过这个，但两块打乱了时间：
//! 一段对白被拆成「我说过的」和「别人说过的」，模型读到的先后已经不是事情
//! 发生的先后。现在改成一条按时间排的列表：每条发言自成一段，归属由段的
//! `speaker` 给出；换簇处在两条发言之间插一行 `---`，它自己也是一段。
//!
//! 可见性仍是**上游**的事：`judge_turns` 按每条记录自己的场景判，`chat.rs`
//! 先过滤再切窗，交到组装器手里的已经是这个角色听得见的那一串。组装器不判，
//! 只排版。

use dio_core::axes::{Annotated, Compressibility, Priority};
use dio_core::composer::flatten_with_positions;
use dio_core::runtime_input::RuntimeInput;
use dio_core::scope::{ConversationScope, ConversationTurn, TurnSpeaker};
use dio_core::session::ids::CharacterId;
use dio_core::session::position::CharacterPosition;
use std::collections::HashMap;

fn ghost() -> CharacterId {
    CharacterId::new("char_00000003")
}

fn minstrel() -> CharacterId {
    CharacterId::new("char_00000004")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000002")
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
        scene_opened_by: String::new(),
        cluster_id: String::new(),
    }
}

/// A line with a recorded place — for the tests about telling "I said that in
/// the alley" from "I said that here".
fn turn_at(speaker: TurnSpeaker, text: &str, scene: &str) -> ConversationTurn {
    ConversationTurn {
        speaker,
        text: text.to_owned(),
        scene: scene.to_owned(),
        scene_opened_by: String::new(),
        cluster_id: String::new(),
    }
}

/// Say which segment this line belongs to, and why that segment opened.
fn in_cluster(mut turn: ConversationTurn, cluster: &str, opened_by: &str) -> ConversationTurn {
    turn.cluster_id = cluster.to_owned();
    turn.scene_opened_by = opened_by.to_owned();
    turn
}

fn positions() -> HashMap<CharacterId, CharacterPosition> {
    let mut m = HashMap::new();
    m.insert(ghost(), trade());
    m.insert(minstrel(), trade());
    m
}

/// Render with the ghost as the observer.
fn render_for_ghost(
    turns: Vec<ConversationTurn>,
    speaker_positions: HashMap<CharacterId, CharacterPosition>,
) -> dio_core::render::RenderedInput {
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

/// The legend, now its own segment rather than the head of a single block.
fn legend(rendered: &dio_core::render::RenderedInput) -> &dio_core::render::RenderedSegment {
    rendered
        .segments
        .iter()
        .find(|s| s.label == "conversation.legend")
        .expect("the observer path opens with the legend")
}

/// One line of the conversation column: somebody's words, or a boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Said(TurnSpeaker, String),
    Break(String),
}

fn said(who: TurnSpeaker, text: &str) -> Line {
    Line::Said(who, text.to_owned())
}

fn broke(text: &str) -> Line {
    Line::Break(text.to_owned())
}

/// Every turn and boundary, in the order the renderer produced them.
///
/// Turns carry their attribution through `speaker`; the text is the raw line,
/// with no `**id**：` / `*id*：` prefix spliced in.
fn column(rendered: &dio_core::render::RenderedInput) -> Vec<Line> {
    rendered
        .segments
        .iter()
        .filter_map(|s| {
            if s.label.starts_with("conversation.recent_context[") {
                Some(Line::Said(
                    s.speaker.clone().expect("a turn carries its speaker"),
                    s.text.clone(),
                ))
            } else if s.label.starts_with("conversation.transition[") {
                Some(Line::Break(s.text.clone()))
            } else {
                None
            }
        })
        .collect()
}

/// The boundary lines alone, in order.
fn transitions(rendered: &dio_core::render::RenderedInput) -> Vec<String> {
    rendered
        .segments
        .iter()
        .filter(|s| s.label.starts_with("conversation.transition["))
        .map(|s| s.text.clone())
        .collect()
}

// ─── one column, not two blocks ─────────────────────────────────────────────

#[test]
fn one_column_in_time_order_with_the_speaker_on_every_line() {
    let r = render_for_ghost(
        vec![
            turn(
                TurnSpeaker::Character { id: ghost() },
                "这儿是渡口。我是收簿子的。",
            ),
            turn(TurnSpeaker::User { id: user() }, "船什么时候来"),
            turn(
                TurnSpeaker::Character { id: minstrel() },
                "我，是这里的琴师。",
            ),
        ],
        positions(),
    );

    let labels = labels(&r);
    assert!(
        labels
            .iter()
            .any(|l| l == "conversation.recent_context[0]"),
        "the window is one time-ordered column: {labels:?}"
    );
    assert!(
        !labels
            .iter()
            .any(|l| l.contains("own_turns") || l.contains("other_turns")),
        "the old two-block structure is gone: {labels:?}"
    );

    assert_eq!(
        column(&r),
        vec![
            said(
                TurnSpeaker::Character { id: ghost() },
                "这儿是渡口。我是收簿子的。"
            ),
            said(TurnSpeaker::User { id: user() }, "船什么时候来"),
            said(
                TurnSpeaker::Character { id: minstrel() },
                "我，是这里的琴师。"
            ),
        ],
        "order is the recorded order, and `speaker` says who spoke"
    );
}

#[test]
fn the_column_opens_with_the_legend_that_defines_every_mark() {
    let r = render_for_ghost(
        vec![turn(TurnSpeaker::Character { id: ghost() }, "一句")],
        positions(),
    );

    let labels = labels(&r);
    let legend_at = labels
        .iter()
        .position(|l| l == "conversation.legend")
        .expect("the legend is its own segment");
    let first_turn = labels
        .iter()
        .position(|l| l == "conversation.recent_context[0]")
        .expect("the first turn follows the legend");
    assert!(
        legend_at < first_turn,
        "the legend opens the column: {labels:?}"
    );

    let seg = legend(&r);
    assert!(seg.speaker.is_none(), "the legend belongs to nobody");
    let text = &seg.text;
    assert!(text.starts_with("【对话记录】"), "{text}");
    assert!(text.contains("按时间顺序"), "{text}");
    assert!(text.contains("---"), "{text}");
    assert!(text.contains("换了场景或在场的人变了"), "{text}");
    // 新记号里只剩 `---`；归属由 `speaker` 给出，不再有加粗 / 斜体。
    assert!(!text.contains("加粗"), "{text}");
    assert!(!text.contains("斜体"), "{text}");
    assert!(!text.contains("own_turns"), "{text}");
}

// ─── the scene that is not mine ─────────────────────────────────────────────
//
// 这一组以前断言「组装器把不在同一场景的话删掉」。那个职责已经交回上游：
// `judge_turns` 按**每条记录自己的场景**判，`chat.rs` 先过滤再切窗，交到组装器
// 手里的已经是这个角色听得见的那一串。组装器再按「现在站在哪」判一次，是两个
// 答案 —— 而且后一个会把听过的忘掉（人搬走之后）、会让没有地图的会话整块丢掉
// 其他角色的台词（两侧都没位置 → `is_audible` 一律 false）。
//
// 所以这一组改测**组装器不判**：给什么就摆什么。

#[test]
fn a_line_from_another_room_is_rendered_as_given_not_rejudged() {
    // 琴师现在站在岸边，观察者站在石阶。上游已经判过这句话该不该来；组装器
    // 不该拿「现在站在哪」再判一遍。
    let mut ps = positions();
    ps.insert(minstrel(), elsewhere());

    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: minstrel() },
            "我从岸边说的话",
        )],
        ps,
    );

    let joined = texts(&r).join("\n");
    assert!(
        joined.contains("我从岸边说的话"),
        "the composer places what it is handed: {joined}"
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

/// 位置表里**没有**这个说话人。
///
/// 这不是假想的形状 —— 角色被删掉而它说过的行还在转录里、老数据没写过位置、
/// 一次会话的名单比转录短，都会走到这里。组装器不因此删它：说不出谁站在哪，
/// 是「没有地图的会话只有一间屋子」，而 `judge_turns` 对两侧都没位置的情形正是
/// 这么判的。删在这里，就是同一个问题两个答案，而且删掉的是已经判过该给的。
#[test]
fn a_speaker_nobody_can_place_is_still_rendered() {
    let mut ps = HashMap::new();
    ps.insert(ghost(), trade()); // 只有我在；琴师的位置没人知道

    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: minstrel() },
            "没人知道我在哪",
        )],
        ps,
    );

    let joined = texts(&r).join("\n");
    assert!(
        joined.contains("没人知道我在哪"),
        "no position on record is not a reason for the composer to drop a line: {joined}"
    );
}

/// 没有地图的会话：连**观察者自己**站在哪都说不出。
///
/// 三句都要在，而且标签要对。这正是「组装器不判」最要紧的一格：`is_audible`
/// 对两个 `None` 一律返回 false，若组装器还留着那道闸，一整局没有地图的会话里
/// 其他角色的台词会**全部消失** —— 只剩用户的话和它自己的话，而 `judge_turns`
/// 对这种会话判的是「一屋，都听得见」。
#[test]
fn nothing_is_dropped_when_the_observer_cannot_be_placed() {
    let r = render_for_ghost_at(
        vec![
            turn(TurnSpeaker::Character { id: ghost() }, "MINE（我说的话）"),
            turn(TurnSpeaker::User { id: ghost() }, "USER（用户说的话）"),
            turn(
                TurnSpeaker::Character { id: minstrel() },
                "OTHER（别人说的话）",
            ),
        ],
        positions(),
        None,
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::Character { id: ghost() }, "MINE（我说的话）"),
            said(TurnSpeaker::User { id: ghost() }, "USER（用户说的话）"),
            said(
                TurnSpeaker::Character { id: minstrel() },
                "OTHER（别人说的话）"
            ),
        ]
    );
}

#[test]
fn the_users_words_are_labelled_as_the_users() {
    let r = render_for_ghost(
        vec![
            turn(TurnSpeaker::Character { id: ghost() }, "我说的"),
            // 用户句：用户就在场，标签是用户 id，不是「别人」。
            turn(TurnSpeaker::User { id: user() }, "用户说的"),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::Character { id: ghost() }, "我说的"),
            said(TurnSpeaker::User { id: user() }, "用户说的"),
        ]
    );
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
        "and it is split neither by block nor by label: {labels:?}"
    );
    let joined = texts(&r).join("\n");
    assert!(
        !joined.contains("【对话记录】"),
        "no labels without an observer to label for: {joined}"
    );
}

// ─── where a line was said ──────────────────────────────────────────────────
//
// 换场行只在**簇**变了时插一次，措辞由这条消息所属簇的 `scene_opened_by`
// 决定。路径没变、人变了（`cast`）同样是一段新的簇；空串不知道就不猜。

#[test]
fn a_change_of_room_writes_the_two_paths() {
    let r = render_for_ghost(
        vec![
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "我在岸边说的。",
                    "冥界/渡口/岸边",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "我在石阶说的。",
                    "冥界/渡口/石阶",
                ),
                "C-2",
                "scene",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(
                TurnSpeaker::Character { id: ghost() },
                "我在岸边说的。"
            ),
            broke("--- 场景由 冥界/渡口/岸边 切换至 冥界/渡口/石阶"),
            said(
                TurnSpeaker::Character { id: ghost() },
                "我在石阶说的。"
            ),
        ]
    );
}

#[test]
fn the_same_cluster_carries_no_boundary_line() {
    let r = render_for_ghost(
        vec![
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "我在石阶说的。",
                    "冥界/渡口/石阶",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "还是石阶。",
                    "冥界/渡口/石阶",
                ),
                "C-0",
                "start",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(
                TurnSpeaker::Character { id: ghost() },
                "我在石阶说的。"
            ),
            said(
                TurnSpeaker::Character { id: ghost() },
                "还是石阶。"
            ),
        ],
        "nothing changed, so no boundary splits the two lines"
    );
    assert!(
        transitions(&r).is_empty(),
        "nothing changed, so nothing is marked: {:?}",
        transitions(&r)
    );
    let all = texts(&r).join("\n");
    assert!(
        !all.contains("（以下是在"),
        "the old scene stamp is gone: {all}"
    );
}

/// 人变了、地方没变：一行说明，不点名。
///
/// composer 拿不到两段簇的成员集合，编一个人名比不写更糟。所以写「在场的人
/// 变了」；谁进出由上游的成员数据回答，不在这一层猜。
#[test]
fn a_change_of_cast_writes_that_the_people_changed_without_naming_them() {
    let r = render_for_ghost(
        vec![
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "你先说。",
                    "冥界/渡口/石阶",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: minstrel() },
                    "我在这儿听着。",
                    "冥界/渡口/石阶",
                ),
                "C-1",
                "cast",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::Character { id: ghost() }, "你先说。"),
            broke("--- 在场的人变了，场景未变"),
            said(
                TurnSpeaker::Character { id: minstrel() },
                "我在这儿听着。"
            ),
        ]
    );
}

#[test]
fn an_unrecorded_place_is_not_stamped() {
    // Empty is "nobody recorded a place", not "somewhere else". Writing
    // 「（以下是在  说的）」 or inventing a transition would be a sentence the
    // model reads as fact.
    let r = render_for_ghost(
        vec![turn(
            TurnSpeaker::Character { id: ghost() },
            "我在一个没记下来的地方说的。",
        )],
        positions(),
    );

    assert!(
        transitions(&r).is_empty(),
        "an unknown place gets no boundary line: {:?}",
        transitions(&r)
    );
    assert_eq!(
        column(&r),
        vec![said(
            TurnSpeaker::Character { id: ghost() },
            "我在一个没记下来的地方说的。"
        )],
        "the line is kept verbatim, with no invented place"
    );
    let all = texts(&r).join("\n");
    assert!(
        !all.contains("（以下是在"),
        "no half-built sentence anywhere: {all}"
    );
}

#[test]
fn coming_back_here_after_another_room_is_marked_again() {
    // A → B → A is two moves, so two boundaries. Marking only the lines that
    // differ from "here" would silently claim the third line was said here all
    // along, and the trajectory would be unrecoverable.
    let r = render_for_ghost(
        vec![
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "岸边一。",
                    "冥界/渡口/岸边",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "石阶一。",
                    "冥界/渡口/石阶",
                ),
                "C-1",
                "scene",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: ghost() },
                    "岸边二。",
                    "冥界/渡口/岸边",
                ),
                "C-2",
                "scene",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::Character { id: ghost() }, "岸边一。"),
            broke("--- 场景由 冥界/渡口/岸边 切换至 冥界/渡口/石阶"),
            said(TurnSpeaker::Character { id: ghost() }, "石阶一。"),
            broke("--- 场景由 冥界/渡口/石阶 切换至 冥界/渡口/岸边"),
            said(TurnSpeaker::Character { id: ghost() }, "岸边二。"),
        ]
    );
}

// ─── the two required new cases ─────────────────────────────────────────────

/// 四条消息、两次换场：顺序、归属、换场行全对。
#[test]
fn four_lines_and_two_boundaries_keep_their_order_and_speakers() {
    let r = render_for_ghost(
        vec![
            in_cluster(
                turn_at(
                    TurnSpeaker::User { id: user() },
                    "船什么时候来",
                    "冥界/渡口/石阶",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::Character { id: minstrel() },
                    "今夜不来",
                    "冥界/渡口/石阶",
                ),
                "C-0",
                "start",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::User { id: user() },
                    "那我出去看看",
                    "冥界/渡口/石阶",
                ),
                "C-1",
                "cast",
            ),
            in_cluster(
                turn_at(
                    TurnSpeaker::User { id: user() },
                    "到岸边了",
                    "冥界/渡口/岸边",
                ),
                "C-2",
                "scene",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::User { id: user() }, "船什么时候来"),
            said(
                TurnSpeaker::Character { id: minstrel() },
                "今夜不来"
            ),
            broke("--- 在场的人变了，场景未变"),
            said(TurnSpeaker::User { id: user() }, "那我出去看看"),
            broke("--- 场景由 冥界/渡口/石阶 切换至 冥界/渡口/岸边"),
            said(TurnSpeaker::User { id: user() }, "到岸边了"),
        ]
    );
}

/// `scene_opened_by` 为空：不猜，不插换场行 —— 哪怕路径确实变了。
#[test]
fn an_unknown_opening_reason_never_inserts_a_boundary_line() {
    let r = render_for_ghost(
        vec![
            turn_at(TurnSpeaker::User { id: user() }, "第一句", "冥界/渡口/石阶"),
            turn_at(
                TurnSpeaker::Character { id: minstrel() },
                "第二句",
                "冥界/渡口/岸边",
            ),
        ],
        positions(),
    );

    assert_eq!(
        column(&r),
        vec![
            said(TurnSpeaker::User { id: user() }, "第一句"),
            said(
                TurnSpeaker::Character { id: minstrel() },
                "第二句"
            ),
        ],
        "empty is unknown, and unknown is silent"
    );
    assert!(
        transitions(&r).is_empty(),
        "empty is unknown, and unknown is silent"
    );
}
