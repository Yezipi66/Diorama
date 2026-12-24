//! 台词落库前的占位符校验：清单第 7 项。
//!
//! # 这一层在挡什么
//!
//! 台词正文里的 `{{char_XXXXXXXX:名字}}` 是**身份标记** —— id 是身份，
//! 名字是快照。落库前必须校验一遍，因为模型会犯三种错，每一种都会留下
//! 一句用户看得见的坏话：
//!
//! 1. **越界**：写出一个它这一回合根本感知不到的人。落库之后，检索、
//!    结算、关系更新都会把这句话当真。
//! 2. **旧写法 / 坏语法**：`{{char:char_00000002}}`、跨行残片
//!    `{{char_0000\n0003:鬼差}}`。用户会在界面上看到半截 `{{`。
//! 3. **裸名字**：模型没写占位符，只写了「鬼差」。系统应当**兜底转录** ——
//!    不是让用户去裁决（#12 补充条）。
//!
//! # 校验的顺序是规格定的
//!
//! **合并换行 → 扫描 → 降级/转录 → 剥残片 → 计数**。先合并再扫描，
//! 否则 `{{char_0000` 这种跨行残片会原样显示给用户。
//!
//! # 候选集
//!
//! 候选集 = **本回合该角色确实感知到的人**，不是整个世界，更不是角色库。
//! 「感知到」就是 `perceive_nearby` 判的那两档：同场景看得清、同区域隔
//! 一道墙见身影、更远感知不到。

use dio_app::chat::{audit_placeholders, referable_cast_for_test, PlaceholderTally, ReferableCast};
use dio_core::session::{CharacterId, CharacterPosition, HealthStatus};
use dio_core::CharacterCard;

const PAINTER: &str = "char_00000001";
const HEALER: &str = "char_00000002";
const STRANGER: &str = "char_00000003";
const USER: &str = "user_00000001";

fn card(id: &str, name: &str) -> CharacterCard {
    serde_json::from_value(serde_json::json!({
        "schema_version": "v0",
        "character_id": id,
        "core": {
            "name": name,
            "species": "人类",
            "core_identity": "游方画师",
            "core_personality": ["沉静"],
            "core_principles": ["不伤人"],
            "role_anchors": ["画师"]
        }
    }))
    .expect("fixture card parses")
}

/// 一个候选集：画师与药师在同一区域，陌生人在另一个区域。
fn cast() -> ReferableCast {
    let mut cast = ReferableCast::empty();
    cast.add(CharacterId::new(PAINTER), "画师", true);
    cast.add(CharacterId::new(HEALER), "药师", true);
    cast.add(CharacterId::new(USER), "旅人", false);
    cast
}

// -----------------------------------------------------------------------
// 一、模型直接写对占位符
// -----------------------------------------------------------------------

/// 候选集里的人，模型写的占位符**原样落库**。
///
/// 「原样」是这条断言的全部：落库存的是占位符**原文**，因为 id 是身份、
/// 名字是快照 —— 改名之后由读时的 cast 纠正，存的时候不能替它做决定。
#[test]
fn a_reference_to_someone_in_the_candidate_set_is_kept_verbatim() {
    let (body, audit) = audit_placeholders(
        "（合上簿子）{{char_00000002:药师}}抬眼看了你一眼。",
        &cast(), None,
    );
    assert_eq!(body, "（合上簿子）{{char_00000002:药师}}抬眼看了你一眼。");
    assert_eq!(audit.kept, 1);
    assert_eq!(audit.degraded, 0);
    assert_eq!(audit.transcribed, 0);
}

// -----------------------------------------------------------------------
// 二、越界的 id 降级
// -----------------------------------------------------------------------

/// 不在候选集里的 id —— **在册但没感知到** —— 降级为纯文本名字。
///
/// 这是阻塞项 2 要的用例：B 在 `character_states` 里（在整个世界里），
/// 但 B 不在 A 的感知范围内，所以 A 的台词里写 B 必须降级。
///
/// 降级之后是**名字**而不是 id：用户看到的是故事，不是 `char_00000003`。
#[test]
fn a_reference_to_someone_out_of_reach_is_degraded_to_plain_text() {
    let (body, audit) = audit_placeholders("{{char_00000003:陌生人}}在门外站着。", &cast(), None);
    assert_eq!(body, "陌生人在门外站着。");
    assert_eq!(audit.kept, 0);
    assert_eq!(audit.degraded, 1);
    assert!(
        !body.contains("char_"),
        "the id must never reach the reader: {body}"
    );
}

/// 编造的 id（不在任何名册里）也一样降级。
#[test]
fn an_invented_id_is_degraded_to_plain_text() {
    let (body, audit) = audit_placeholders("{{char_00009999:某人}}说了一句。", &cast(), None);
    assert_eq!(body, "某人说了一句。");
    assert_eq!(audit.degraded, 1);
    assert!(!body.contains("char_"), "{body}");
}

/// 一句里既有够得着的、也有够不着的：前者留、后者降级。
#[test]
fn a_mixed_sentence_keeps_what_it_may_and_degrades_what_it_may_not() {
    let (body, audit) = audit_placeholders(
        "{{char_00000002:药师}}和{{char_00000003:陌生人}}一起站在门外。",
        &cast(), None,
    );
    assert_eq!(body, "{{char_00000002:药师}}和陌生人一起站在门外。");
    assert_eq!(audit.kept, 1);
    assert_eq!(audit.degraded, 1);
}

// -----------------------------------------------------------------------
// 三、坏语法与跨行残片
// -----------------------------------------------------------------------

/// 跨行残片先合并、再扫描 —— 用户看到的是一个正常的引用，不是半截 `{{`。
///
/// 这是规格第 3 节的核心用例，也是「先合并再扫描」这条顺序存在的理由。
#[test]
fn a_reference_split_across_lines_is_merged_before_it_is_scanned() {
    let (body, audit) = audit_placeholders("他说：{{char_0000\n0002:药师}}来了。", &cast(), None);
    assert!(
        !body.contains("{{char_0000\n"),
        "the fragment must not survive: {body}"
    );
    assert_eq!(body, "他说：{{char_00000002:药师}}来了。");
    assert_eq!(audit.kept, 1);
}

/// 合并之后的残片里若 id 不合法，**整段剥掉**，不留 id 片段。
///
/// 「剥成它里面的名字」只在名字那半是**人名**时成立；名字那半是 id 时
/// 留着它等于把 `char_00000002` 露给用户。
#[test]
fn a_fragment_without_a_name_is_dropped_whole() {
    let (body, audit) = audit_placeholders("他说：{{char_0000\n0002}}来了。", &cast(), None);
    assert!(!body.contains("{{"), "{body}");
    assert!(!body.contains("char_"), "{body}");
    assert_eq!(body, "他说：来了。");
    assert_eq!(audit.degraded, 1);
}

/// 旧写法（`{{char:ID}}`）落库时降级 —— 用户看不到 `{{`。
///
/// 旧写法里右边是一个合法的 id，所以它能还原出**名字**；但只有够得着的
/// 人才留名字（越界的人连名字都不该出现在这句话里）。
#[test]
fn the_old_spelling_is_degraded_and_the_reader_sees_a_name() {
    let (body, audit) = audit_placeholders("{{char:char_00000002}}点了点头。", &cast(), None);
    assert_eq!(body, "药师点了点头。");
    assert!(!body.contains("{{"), "{body}");
    assert_eq!(audit.degraded, 1);
}

/// 旧写法指着一个越界的人：连名字都不给。
#[test]
fn the_old_spelling_pointing_out_of_reach_gives_no_name() {
    let (body, _) = audit_placeholders("{{char:char_00000003}}点了点头。", &cast(), None);
    assert!(!body.contains("陌生人"), "{body}");
    assert!(!body.contains("char_"), "{body}");
}

/// 不闭合的 `{{` 整段剥掉。
#[test]
fn an_unclosed_brace_is_dropped_whole() {
    let (body, audit) = audit_placeholders("他说：{{char_00000002 来了。", &cast(), None);
    assert!(!body.contains("{{"), "{body}");
    assert!(!body.contains("char_"), "{body}");
    assert_eq!(audit.degraded, 1);
}

/// 空名字的引用（`{{char_00000002:}}`）剥成候选集里的名字。
///
/// 空名字是 `scan` 拒绝的写法，但**候选集知道这个人叫什么**，所以这里能
/// 救回来 —— 这正是「名字是快照、cast 是真相」的一个小体现。
#[test]
fn a_reference_with_no_name_beside_it_falls_back_to_the_cast() {
    let (body, audit) = audit_placeholders("{{char_00000002:}}点了点头。", &cast(), None);
    assert_eq!(body, "药师点了点头。");
    assert_eq!(audit.degraded, 1);
}

// -----------------------------------------------------------------------
// 四、裸名字兜底转录
// -----------------------------------------------------------------------

/// 候选集里**恰好**匹配一个的裸名字 → 转成占位符。
#[test]
fn a_bare_name_matching_exactly_one_candidate_is_transcribed() {
    let (body, audit) = audit_placeholders("药师把伞递了过来。", &cast(), None);
    assert_eq!(body, "{{char_00000002:药师}}把伞递了过来。");
    assert_eq!(audit.transcribed, 1);
    assert_eq!(audit.kept, 0);
}

/// 候选集里**零个**匹配的裸名字 → 保留纯文本。
#[test]
fn a_bare_name_matching_nothing_is_left_alone() {
    let (body, audit) = audit_placeholders("那个陌生人站在门口。", &cast(), None);
    assert_eq!(body, "那个陌生人站在门口。");
    assert_eq!(audit.transcribed, 0);
}

/// 候选集里**多个**匹配的裸名字（重名）→ 保留纯文本。
///
/// 转错比不转坏得多：不转只是少一个 id，转错是把一句话安到别人头上。
#[test]
fn a_bare_name_matching_two_candidates_is_left_alone() {
    let mut cast = ReferableCast::empty();
    cast.add(CharacterId::new(HEALER), "无名", true);
    cast.add(CharacterId::new(STRANGER), "无名", true);
    let (body, audit) = audit_placeholders("无名走了过来。", &cast, None);
    assert_eq!(body, "无名走了过来。");
    assert_eq!(audit.transcribed, 0);
}

/// 泛称前缀不转：「一个旅人」说的是一类人，不是某个人。
#[test]
fn a_generic_mention_is_not_transcribed() {
    let (body, audit) = audit_placeholders("一个旅人走了进来。", &cast(), None);
    assert_eq!(body, "一个旅人走了进来。");
    assert_eq!(audit.transcribed, 0);
}

/// 玩家的裸名字不转：「旅人」本身就是泛称。
///
/// 但模型**明确写了占位符**时，玩家的占位符是留着的 —— 那个形式不含糊。
#[test]
fn the_players_bare_name_is_not_transcribed_but_their_placeholder_is_kept() {
    let (body, audit) = audit_placeholders("旅人走了进来。", &cast(), None);
    assert_eq!(body, "旅人走了进来。");
    assert_eq!(audit.transcribed, 0);

    let (body, audit) = audit_placeholders("{{user_00000001:旅人}}走了进来。", &cast(), None);
    assert_eq!(body, "{{user_00000001:旅人}}走了进来。");
    assert_eq!(audit.kept, 1);
    assert_eq!(audit.degraded, 0);
}

/// 复数后缀不转：「药师们」不是那一个人。
#[test]
fn a_plural_mention_is_not_transcribed() {
    let (body, audit) = audit_placeholders("药师们站在门口。", &cast(), None);
    assert_eq!(body, "药师们站在门口。");
    assert_eq!(audit.transcribed, 0);
}

/// 同区域**不同场景**的人：裸名唯一匹配时**必须**转成占位符。
///
/// # 为什么这条路径非钉不可
///
/// 两处规则各判各的：
///
/// * **感知工具给不给 id**（`chat_tools.rs` 的 `observe()`）：同场景给
///   `{{id:名字}}`，**同区域不同场景只回「一个身影」，不给 id**；
/// * **候选集算不算够得着**（`chat.rs` 的 `referable_cast()`）：按
///   `shares_zone` 判，同区域就**在**候选集里。
///
/// 两者的交界处站着一个「隔一道墙」的人：模型**写不出**他的占位符
/// （工具没给 id），却又**可以提到他**（他在候选集里）—— 中间只剩裸名
/// 兜底这一条缝，**这是他进故事的唯一方式**。这条缝没有测试钉着，两处
/// 规则哪天各改一边就会悄悄分叉：他要么从故事里消失（兜底不再转他），
/// 要么凭空多出一个谁都没给过的 id。
///
/// # 这条测试钉的是哪一半
///
/// 工具那一侧的「不给 id」是**另一条规则**，住在 `chat_tools.rs`（私有函数，
/// 这个文件够不着），本测试不去冒充它；本测试钉的是它留下的**后果**——
/// 这个人在候选集里、裸名唯一匹配时，落库前必须转成 `{{id:名字}}`。
///
/// 「同区域不同场景」这个前提在测试里是**断言出来的**，不是口头约定：
/// 下面先验 `shares_zone` 真、`shares_scene` 假，位置语义哪天被改了，
/// 这个用例会在第一行就失败，而不是悄悄降级成一个同场景的普通用例。
#[test]
fn a_bare_name_referring_to_someone_in_the_same_zone_but_a_different_scene_is_transcribed() {
    let hall = CharacterPosition::new("长安", "酒馆", "大厅");
    let yard = CharacterPosition::new("长安", "酒馆", "后院");

    // 这两个位置必须真的构成「同区域不同场景」：
    // 同区域 ⇒ 候选集算他够得着；不同场景 ⇒ 感知工具只给「一个身影」、不给 id。
    // 少了这两条断言，测的就不是这条缝了。
    assert!(
        hall.shares_zone(&yard),
        "the two must share a zone, or the candidate set would never contain them"
    );
    assert!(
        !hall.shares_scene(&yard),
        "the two must be in different scenes, or this is just the ordinary same-scene case"
    );

    let roster = vec![
        (
            CharacterId::new(PAINTER),
            card(PAINTER, "画师"),
            hall.clone(),
            HealthStatus::Normal,
        ),
        (
            CharacterId::new(HEALER),
            card(HEALER, "药师"),
            yard.clone(),
            HealthStatus::Normal,
        ),
    ];
    let cast = referable_cast_for_test(
        &roster,
        Some(&hall),
        &CharacterId::new(PAINTER),
        &CharacterId::new(USER),
        "旅人",
    );

    // 候选集那一侧：同区域不同场景的人**在**里面（够得着）。
    assert!(
        cast.contains(&CharacterId::new(HEALER)),
        "someone one room away is perceived and may be referred to"
    );

    // 兜底那一侧：模型只能写裸名（工具没给他 id），落库前必须转成占位符。
    // 断言看**转录后的正文** —— 「转了」和「没转」必须能区分开。
    let (body, audit) = audit_placeholders("药师隔着墙应了一声。", &cast, None);
    assert_eq!(
        body, "{{char_00000002:药师}}隔着墙应了一声。",
        "the bare name is the only way in for someone the tool gives no id for"
    );
    assert_eq!(audit.transcribed, 1);
    assert_eq!(
        audit.kept, 0,
        "the model could not have written the id itself"
    );
}

// -----------------------------------------------------------------------
// 五、三档计数
// -----------------------------------------------------------------------

/// 三档：模型直接写对 / 兜底转录 / 保留纯文本。
#[test]
fn the_tally_counts_the_three_tiers() {
    let mut tally = PlaceholderTally::default();

    let (_, direct) = audit_placeholders("{{char_00000002:药师}}来了。", &cast(), None);
    tally.record(&direct);

    let (_, transcribed) = audit_placeholders("药师来了。", &cast(), None);
    tally.record(&transcribed);

    let (_, plain) = audit_placeholders("他来了。", &cast(), None);
    tally.record(&plain);

    assert_eq!(tally.lines, 3);
    assert_eq!(tally.direct, 1);
    assert_eq!(tally.transcribed, 1);
    assert_eq!(tally.plain, 1);
}

/// 一句里既有写对的又有转录的，算「写对」—— 那说明模型本来就会写。
#[test]
fn a_sentence_that_was_written_correctly_counts_as_direct() {
    let mut tally = PlaceholderTally::default();
    let (_, audit) = audit_placeholders("{{char_00000002:药师}}和画师一起来了。", &cast(), None);
    tally.record(&audit);
    assert_eq!(tally.direct, 1);
    assert_eq!(tally.transcribed, 0);
}

// -----------------------------------------------------------------------
// 六、候选集怎么判定
// -----------------------------------------------------------------------

/// 候选集是**本回合感知到的人**：同区域的人在里面，不同区域的人不在。
///
/// 这是阻塞项 2 的另一面：A 与 B 在同一个世界（都在 `character_states`），
/// 但 B 在另一个区域，A 感知不到 B，所以 B **不在候选集**。
#[test]
fn the_candidate_set_is_the_people_this_round_was_perceived() {
    let hall = CharacterPosition::new("长安", "酒馆", "大厅");
    let yard = CharacterPosition::new("长安", "酒馆", "后院");
    let other_city = CharacterPosition::new("洛阳", "客栈", "大堂");

    let roster = vec![
        (
            CharacterId::new(PAINTER),
            card(PAINTER, "画师"),
            hall.clone(),
            HealthStatus::Normal,
        ),
        (
            CharacterId::new(HEALER),
            card(HEALER, "药师"),
            yard.clone(),
            HealthStatus::Normal,
        ),
        (
            CharacterId::new(STRANGER),
            card(STRANGER, "陌生人"),
            other_city.clone(),
            HealthStatus::Normal,
        ),
    ];

    let cast = referable_cast_for_test(
        &roster,
        Some(&hall),
        &CharacterId::new(PAINTER),
        &CharacterId::new(USER),
        "旅人",
    );

    // 同区域：感知得到，在候选集里。
    assert!(cast.contains(&CharacterId::new(HEALER)));
    // 另一个区域：感知不到，不在候选集里。
    assert!(!cast.contains(&CharacterId::new(STRANGER)));
    // 说话人自己当然在。
    assert!(cast.contains(&CharacterId::new(PAINTER)));
    // 玩家在（模型可以指代他）。
    assert!(cast.contains(&CharacterId::new(USER)));
}

/// 越界的人即使**在同一个世界**（`character_states` 里有）也要降级。
///
/// 这是规格点名要的那条用例：「在册但未感知」。
#[test]
fn someone_on_file_but_out_of_reach_cannot_be_referenced() {
    let hall = CharacterPosition::new("长安", "酒馆", "大厅");
    let other_city = CharacterPosition::new("洛阳", "客栈", "大堂");
    let roster = vec![
        (
            CharacterId::new(PAINTER),
            card(PAINTER, "画师"),
            hall.clone(),
            HealthStatus::Normal,
        ),
        (
            CharacterId::new(STRANGER),
            card(STRANGER, "陌生人"),
            other_city.clone(),
            HealthStatus::Normal,
        ),
    ];
    let cast = referable_cast_for_test(
        &roster,
        Some(&hall),
        &CharacterId::new(PAINTER),
        &CharacterId::new(USER),
        "旅人",
    );

    let (body, audit) = audit_placeholders("{{char_00000003:陌生人}}来过。", &cast, None);
    assert_eq!(body, "陌生人来过。");
    assert_eq!(audit.degraded, 1);
}

// -----------------------------------------------------------------------
// 七、整条链：提示里有一节，模型写的占位符在落库时被校验
// -----------------------------------------------------------------------

/// 「指代他人」这一节要真的进到模型的提示里。
///
/// 提示里不附角色库映射 —— 模型能拿到的合法 id 只有感知工具返回的那些，
/// 所以这一节必须与那份清单同处一段，否则模型永远学不会那个写法。
///
/// 2026-10-22 起它并进 `tools.available` 当 `### 指代他人` 小节，且带上了
/// 说话人自己的 `{{id:名字}}`（OOC 的解药：模型得知道那个历史前缀指的
/// 就是它自己）。所以这里连「自己是谁」一起断言。
#[test]
fn the_prompt_carries_the_section_about_referring_to_others() {
    let section =
        dio_llm::prompt::reference_others_section(&CharacterId::new(PAINTER), Some("画师"));
    assert!(
        section.contains("perceive_nearby"),
        "the section must name the tool that hands out the ids: {section}"
    );
    assert!(
        section.contains("行首"),
        "the section must forbid a line-leading reference: {section}"
    );
    assert!(
        section.contains("你自己就是 `{{char_00000001:画师}}`"),
        "the section must name the speaker's own placeholder: {section}"
    );
}

// -----------------------------------------------------------------------
// 八、行首的称呼前缀
// -----------------------------------------------------------------------

/// 行首的「占位符 + 冒号」是**称呼**，不是内容 —— 剥掉。
///
/// 上一轮实测：28 条台词里 12 条这样写，而其中 8 条的前缀**不是说话人
/// 自己** —— 读者会以为那是别人在说话。提示里已经写了「不要放在行首」，
/// 模型照样 100% 犯，所以这一层必须兜住。
#[test]
fn a_line_leading_reference_with_a_colon_is_stripped() {
    let (body, audit) = audit_placeholders("{{char_00000002:药师}}：我把伞递了过来。", &cast(), None);
    assert_eq!(body, "我把伞递了过来。");
    assert_eq!(audit.prefixes_stripped, 1);
}

/// 前缀指的是**别人**时也一样剥 —— 它常常是错的。
///
/// 实测里 12 条前缀里有 8 条指错了人。留着它，读者会以为那是另一个人
/// 说的；而说话人框架已经说明了谁在说，前缀没有信息量。
#[test]
fn a_line_leading_prefix_naming_someone_else_is_stripped_too() {
    let (body, audit) = audit_placeholders(
        "{{char_00000003:陌生人}}：（我把琴往膝上搁稳，没动那根没松开的弦）\n我没说话。",
        &cast(), None,
    );
    assert!(
        !body.starts_with("{{char_00000003:陌生人}}"),
        "the wrong prefix must go: {body}"
    );
    assert_eq!(body, "（我把琴往膝上搁稳，没动那根没松开的弦）\n我没说话。");
    assert_eq!(audit.prefixes_stripped, 1);
}

/// 前缀是**自己**时也剥 —— 它同样没有信息量。
#[test]
fn a_line_leading_prefix_naming_the_speaker_is_stripped_too() {
    let (body, audit) = audit_placeholders("{{char_00000001:画师}}：（我点了点头）", &cast(), None);
    assert_eq!(body, "（我点了点头）");
    assert_eq!(audit.prefixes_stripped, 1);
}

/// 句子**中间**的同名引用是**指代**，不剥。
///
/// 剥掉它就把一句话挖空了 —— 「我看见鬼差在弹琴」里的鬼差是内容。
#[test]
fn a_reference_in_the_middle_of_a_sentence_is_not_stripped() {
    let (body, audit) = audit_placeholders("我看见{{char_00000002:药师}}在弹琴。", &cast(), None);
    assert_eq!(body, "我看见{{char_00000002:药师}}在弹琴。");
    assert_eq!(audit.prefixes_stripped, 0);
    assert_eq!(audit.kept, 1);
}

/// 裸名字的「药师：」**不剥** —— 那是模型写的对白引子，属于内容。
///
/// 也不**转**：称呼不是指代，转出来会变成 `{{id:名字}}：` —— 那正是模型
/// 照抄的坏形状。
#[test]
fn a_bare_name_vocative_is_left_alone() {
    let (body, audit) = audit_placeholders("药师：把伞递了过来。", &cast(), None);
    assert_eq!(body, "药师：把伞递了过来。");
    assert_eq!(audit.prefixes_stripped, 0);
    assert_eq!(
        audit.transcribed, 0,
        "a vocative is not a reference: {body}"
    );
}

/// 剥前缀**不改变**三档的判定 —— 它是「多写了」，不是「写错了」。
#[test]
fn stripping_a_prefix_does_not_change_the_tier() {
    let mut tally = PlaceholderTally::default();
    let (_, audit) = audit_placeholders(
        "{{char_00000002:药师}}：我把伞递了过来，{{char_00000001:画师}}看见了。",
        &cast(), None,
    );
    tally.record(&audit);
    assert_eq!(
        tally.direct, 1,
        "the sentence still wrote the reference itself"
    );
    assert_eq!(tally.prefixes_stripped, 1);
}

/// 连续两个前缀都剥掉。
#[test]
fn two_leading_prefixes_are_both_stripped() {
    let (body, audit) = audit_placeholders(
        "{{char_00000001:画师}}：{{char_00000002:药师}}：把伞递了过来。",
        &cast(), None,
    );
    assert_eq!(body, "把伞递了过来。");
    assert_eq!(audit.prefixes_stripped, 2);
}

// ── 行首「说话人自己的名字：」剥掉（#真机实测：多角色回合里模型重复标注说话人）──

#[test]
fn a_leading_prefix_of_the_speaker_himself_is_stripped() {
    let mut cast = ReferableCast::empty();
    cast.add(CharacterId::new("char_00000001"), "加百列", false);
    cast.add(CharacterId::new(HEALER), "药师", true);

    let (body, audit) = audit_placeholders(
        "上前半步，把手按在守卫的枪杆上。\n\n加百列：喏，手续齐全，我签的字。",
        &cast,
        Some("加百列"),
    );
    assert!(
        !body.contains("加百列："),
        "说话人自己的前缀要剥掉：{body}"
    );
    assert!(body.contains("喏，手续齐全"), "正文保留：{body}");
    assert_eq!(audit.prefixes_stripped, 1);
}

#[test]
fn a_leading_prefix_of_someone_else_is_stripped_too() {
    // 别人的名字出现在行首 = 模型分饰多角（把别人的台词写进自己的回复里）。
    // owner 2026-12-24 实测抱怨「米迦勒的扮演者分饰多角」——范围放宽：全部
    // 已知角色名的行首标注都剥标记、保留内容，谁的名字都不例外。
    let mut cast = ReferableCast::empty();
    cast.add(CharacterId::new("char_00000001"), "加百列", false);
    cast.add(CharacterId::new("char_00000002"), "米迦勒", false);

    let (body, audit) = audit_placeholders(
        "米迦勒：手续我担着。",
        &cast,
        Some("加百列"),
    );
    assert!(!body.contains("米迦勒："), "别人的前缀也剥：{body}");
    assert!(body.contains("手续我担着"), "只剥标记，内容保留：{body}");
    assert_eq!(audit.prefixes_stripped, 1);
}

#[test]
fn an_unknown_name_is_still_kept() {
    // 不在候选集里的名字（模型编的路人）不剥：它不是任何已知角色的标注，
    // 可能是内容里的称呼（「船长：开船！」出现在转述里），误剥丢内容。
    let mut cast = ReferableCast::empty();
    cast.add(CharacterId::new("char_00000001"), "加百列", false);

    let (body, _) = audit_placeholders(
        "船长：开船！\n加百列应了一声。",
        &cast,
        Some("加百列"),
    );
    assert!(body.contains("船长："), "未知名字保留：{body}");
}
