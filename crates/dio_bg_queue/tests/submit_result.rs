//! Submit failures must be observable: the caller must not silently drop Err.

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

    // The Ok branch must return a job id — after the fix, chat.rs uses this Ok to decide
    // whether to reset the counter, so the semantics "Ok means the job was actually enqueued" must hold.
    let id = queue
        .submit(JobKind::WriteLlm, payload, None)
        .expect("⭐ 正常提交必须返回 Ok 和 job id");
    assert!(!id.is_empty(), "job id 不能为空");
}
