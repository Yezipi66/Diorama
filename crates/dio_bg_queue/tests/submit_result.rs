//! submit 的失败必须可观测：调用方不能把 Err 丢掉。

use dio_bg_queue::{JobKind, Queue, QueueConfig};

#[test]
fn submit_hands_the_caller_a_job_id() {
    let dir = tempfile::tempdir().unwrap();
    let config = QueueConfig {
        db_path: dir.path().join("jobs.db"),
        ..QueueConfig::default()
    };
    let mut queue = Queue::open(config).unwrap();

    let payload = serde_json::json!({
        "session_id": "story_00000001",
        "character_id": "char_00000113",
    });

    // Ok 分支必须给出 job id —— 修复后 chat.rs 用这个 Ok 来决定是否清零，
    // 所以「Ok 意味着确实入队了」这个语义必须成立。
    let id = queue
        .submit(JobKind::WriteLlm, payload, None)
        .expect("⭐ 正常提交必须返回 Ok 和 job id");
    assert!(!id.is_empty(), "job id 不能为空");
}
