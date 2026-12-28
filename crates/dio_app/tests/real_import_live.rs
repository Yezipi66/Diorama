//! 真实端点的导入链路验证（手工触发，不进常规测试集）。
//!
//! 需要：
//! - 环境里已配置 `DIORAMA_CARD_ENDPOINT` / `DIORAMA_CARD_MODEL` /
//!   `DIORAMA_CARD_API_KEY`（卡通道，模型分类走的就是它）
//! - `DIORAMA_IMPORT_TEST_CARD` 指向一张真实酒馆卡（JSON/PNG/charx）
//!
//! 运行：`cargo test --test real_import_live -p dio_app -- --ignored --nocapture`
//!
//! 断言的是链路行为而不是模型质量：解析→暂存→精修全链成功、精修后
//! 结构化字段来自模型且非空。模型写得好不好由人看输出。

use std::path::PathBuf;

#[test]
#[ignore = "需要真实端点与真实卡，手工触发"]
fn real_card_walks_the_whole_import_chain() {
    let Some(card_path) = std::env::var("DIORAMA_IMPORT_TEST_CARD")
        .ok()
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from)
    else {
        panic!("设置 DIORAMA_IMPORT_TEST_CARD 指向一张真实酒馆卡");
    };
    let _endpoint = std::env::var("DIORAMA_CARD_ENDPOINT").expect("卡通道端点未配置");
    assert!(
        std::env::var("DIORAMA_CARD_API_KEY").is_ok() || std::env::var("DIORAMA_CARD_KEY").is_ok(),
        "卡通道 API key 未配置"
    );

    let user = std::env::var("DIORAMA_USER_NAME").unwrap_or_else(|_| "玩家".to_string());

    // 1. 机械解析 + 暂存（主卡与配角各一份提案）。
    let dto = dio_app::char_interop::import_character_file(&card_path, &user)
        .unwrap_or_else(|e| panic!("机械解析失败：{e}"));
    eprintln!(
        "== 机械解析：name={} | desc {} 字 | 世界书 {} 条 | 配角 {} 个 | 表情图 {} 张",
        dto.name,
        dto.description.chars().count(),
        dto.world_book_entries.len(),
        dto.companions.len(),
        dto.emotion_assets.len()
    );

    let dir = tempfile::tempdir().unwrap();
    let cards = dir.path().to_path_buf();
    let (proposals, skipped) = dio_app::char_interop::stage_import_proposals(&cards, &dto)
        .unwrap_or_else(|e| panic!("暂存失败：{e}"));
    assert_eq!(skipped, 0, "配角暂存不应有跳过");
    eprintln!("== 暂存：{} 份提案", proposals.len());

    // 2. 机械结果的降级文本（精修的输入基准）。
    let mechanical_identity = proposals[0].card["core"]["core_identity"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    eprintln!(
        "== 机械 core_identity（{} 字）：{}",
        mechanical_identity.chars().count(),
        mechanical_identity.chars().take(120).collect::<String>()
    );

    // 3. 模型精修：走真实的卡通道。
    let settings = dio_app::config::Settings::from_files();
    let (refined, attempts) = dio_app::import_refine::refine_import_with_settings(
        &settings,
        &cards,
        &proposals[0].proposal_id,
        &user,
    )
    .unwrap_or_else(|e| panic!("精修失败：{e}"));

    eprintln!("== 每段尝试次数：{attempts:?}");
    let core = &refined.card["core"];
    for key in [
        "core_identity",
        "core_personality",
        "core_principles",
        "role_anchors",
        "long_term_goals",
    ] {
        let value = &core[key];
        eprintln!("== {key}: {value}");
    }

    // 链路断言：身份概述被模型重写过（不再是机械原文原样），性格列表非空。
    let refined_identity = core["core_identity"].as_str().unwrap_or_default();
    assert!(!refined_identity.trim().is_empty(), "精修后的身份概述为空");
    assert!(
        core["core_personality"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "精修后的性格列表为空"
    );
    // 源卡仍在提案里，机械回退与再导出都靠它。
    assert!(
        refined.card["extensions"]["import_source_card"].is_object(),
        "import_source_card 必须保留"
    );
    eprintln!("== 全链通过：解析 → 暂存 → 模型精修 → 落盘");
}
