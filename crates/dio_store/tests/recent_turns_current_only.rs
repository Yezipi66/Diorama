//! `recent_turns` 只返回「**现在这一版**」对话（问题 4，真机验收 2026-10-21：
//! 撤回的旧版本仍在界面上显示）。
//!
//! `/edit`、`/retry` 留下的旧行仍留在库里（那是证据，不是垃圾），但它不属于
//! 「现在」—— 界面时间线与对话窗口读的都是 `recent_turns`，过滤必须发生在
//! 这里。`turn()` 按 id 读单行**不过滤**：旧版本必须还读得回来。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;

fn session() -> SessionId {
    SessionId::new("s1")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn append(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> TurnId {
    repo.append_turn(NewTurn::new(session(), user(), SourceType::UserMessage, body).unwrap())
        .unwrap()
}

fn bodies(repo: &SqliteCharacterMemoryRepository) -> Vec<String> {
    repo.recent_turns(&session(), 100)
        .expect("turns read")
        .iter()
        .map(|t| t.body.clone())
        .collect()
}

/// `/edit` 之后，被取代的旧版本不再出现在「现在这一版」里。
///
/// 这是界面上那个 bug 的精确形状：`replace_turn_in_place` 把旧行**停到计数器
/// 最高值**（seq 最大），所以不加过滤时 `recent_turns` 的 newest-first 会把
/// 旧版本排在最前面 —— 撤回的内容反而最后显示。
#[test]
fn an_edited_away_version_leaves_the_current_conversation_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let mut repo = SqliteCharacterMemoryRepository::open(&path).unwrap();

    append(&mut repo, "第一句");
    let old = append(&mut repo, "第二句（旧版）");
    append(&mut repo, "第三句");

    let new = repo
        .replace_turn_in_place(
            NewTurn::new(session(), user(), SourceType::UserMessage, "第二句（新版）")
                .expect("a valid turn"),
            &old,
        )
        .expect("replaced in place");

    assert_eq!(
        bodies(&repo),
        vec!["第一句", "第二句（新版）", "第三句"],
        "被取代的旧行不在现在这一版里"
    );

    // bug 的精确形状：`replace_turn_in_place` 把旧行**停到计数器最高值**，
    // 所以不加过滤时 seq 最大的就是旧版本 —— newest-first 的读法会把它排
    // 在最前面（撤回的内容反而最后显示）。
    let old_row = repo.turn(&old).expect("the old version stays readable");
    let parked_seq = old_row.seq;
    let newest_current_seq = repo.recent_turns(&session(), 100).expect("current turns")[2].seq;
    assert!(
        parked_seq > newest_current_seq,
        "旧行的 seq 是最大的：{parked_seq}"
    );

    // LIMIT 在**过滤之后**生效：只剩 1 条时拿到的是当前版本，不是 seq 最大
    // 的旧行。
    let top = repo.recent_turns(&session(), 1).expect("one turn");
    assert_eq!(top.len(), 1);
    assert_ne!(top[0].id, old, "seq 最大的旧行必须被滤掉");
    assert_eq!(top[0].body, "第三句");

    // 证据不灭：旧行按 id 仍读得回来，且标着被谁取代。
    assert_eq!(old_row.superseded_by, new.as_str());
}
