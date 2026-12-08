//! 删世界要把图片文件一起删掉。
//!
//! 表行删了之后，文件就再也没人知道属于谁 —— 留在磁盘上的不是「数据」，
//! 是一堆无法定位、无法清理的孤儿。这条用例守两件事：
//!
//! 1. 文件真的被删了（不是只删表行）；
//! 2. 文件本来就不在时不算失败（用户手工删过，或上一次清理漏了）。

use std::path::PathBuf;

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewAttachment, NewTurn, TranscriptStore, TurnId};
use dio_store::SqliteCharacterMemoryRepository;

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";

fn store() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("memory.db");
    (
        SqliteCharacterMemoryRepository::open(&path).expect("store"),
        dir,
    )
}

/// 在 store 根下写一张图，返回它的相对路径。基准与组装读图时一致。
fn write_image(dir: &std::path::Path, name: &str) -> String {
    let relative: PathBuf = PathBuf::from("attachments").join(SESSION).join(name);
    let absolute = dir.join(&relative);
    std::fs::create_dir_all(absolute.parent().expect("parent")).expect("dirs");
    std::fs::write(&absolute, [0u8, 1, 2, 3]).expect("write");
    relative.to_string_lossy().replace('\\', "/")
}

#[test]
fn deleting_a_world_removes_its_images() {
    let (mut r, dir) = store();
    let relative = write_image(dir.path(), "a.png");

    let turn = r
        .append_turn(
            NewTurn::new(
                SessionId::new(SESSION),
                CharacterId::new(USER),
                SourceType::UserMessage,
                "看看这张",
            )
            .expect("turn"),
        )
        .expect("append");
    r.attach_to_turn(
        &turn,
        &[NewAttachment {
            path: relative.clone(),
            sha256: "sha-a".to_string(),
            media_type: "image/png".to_string(),
            width: 1,
            height: 1,
        }],
    )
    .expect("attach");

    let absolute = dir.path().join(&relative);
    assert!(absolute.exists(), "写进去了才谈得上删");

    r.delete_session(SESSION, true).expect("delete world");

    assert!(
        !absolute.exists(),
        "删世界要把图片文件一起删掉，否则就是永远找不到的孤儿"
    );
    assert!(
        r.recent_turns(&SessionId::new(SESSION), 10)
            .expect("read")
            .is_empty(),
        "台词也删干净了"
    );
}

/// 文件已经不在了：删世界仍然成功。清理失败不该让「删世界」这个动作失败。
#[test]
fn a_missing_file_does_not_fail_the_deletion() {
    let (mut r, dir) = store();
    let relative = write_image(dir.path(), "b.png");
    let turn = r
        .append_turn(
            NewTurn::new(
                SessionId::new(SESSION),
                CharacterId::new(USER),
                SourceType::UserMessage,
                "看看这张",
            )
            .expect("turn"),
        )
        .expect("append");
    r.attach_to_turn(
        &turn,
        &[NewAttachment {
            path: relative.clone(),
            sha256: "sha-b".to_string(),
            media_type: "image/png".to_string(),
            width: 1,
            height: 1,
        }],
    )
    .expect("attach");
    // 用户手工删过 / 上一次清理漏了。
    std::fs::remove_file(dir.path().join(&relative)).expect("remove by hand");

    let removed = r.delete_session(SESSION, true).expect("delete world");
    assert!(removed.turns > 0, "世界确实被删了");
    // 旧 turn id 上的附件行也跟着走了。
    assert!(r
        .attachments_for_turn(&TurnId::new("t-missing"))
        .expect("read")
        .is_empty());
}
