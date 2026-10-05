//! ⭐ backstop 清零必须与成功提交绑定。
//!
//! 删除前，`chat.rs` 的 `record_write` 在 `if let Some(writer)` 块之外
//! 无条件执行，所以「没配 write model」「没有队列」「submit 失败」三条路径
//! 都会白清一整个 SELF_WRITE_ROUNDS 周期（默认 50 用户轮）——角色以为
//! 自己已经回顾过了，实际什么都没发生。
//!
//! 这个文件测的是 `SelfWriteCounter` 的真实清零语义。调用位置的验证
//! 在真实运行探针里。

use dio_app::self_write_counter::SelfWriteCounter;
use dio_core::session::CharacterId;

fn id(n: &str) -> CharacterId {
    CharacterId::new(n)
}

/// 把某个角色喂到刚好到期。
fn due_after(silence_rounds: usize) -> (SelfWriteCounter, CharacterId) {
    let mut c = SelfWriteCounter::with_threshold(silence_rounds);
    let a = id("char_00000113");
    for _ in 0..silence_rounds {
        c.observe_round([a.clone()]);
    }
    assert!(c.is_due(&a), "喂满阈值后必须到期");
    (c, a)
}

/// ⭐ 提交失败时调用方不调 record_write，角色必须保持 due。
///
/// 修复后 `record_write` 只在 `queue.submit` 返回 `Ok` 的分支里被调用；
/// Err 分支走到这里就停住了。这个测试模拟那一侧。
#[test]
fn a_failed_submission_leaves_the_character_still_due() {
    let (c, a) = due_after(2);

    // 提交失败：调用方什么都不做（修复后 record_write 在 Ok 分支里）
    // c.record_write(&a);

    assert!(
        c.is_due(&a),
        "⭐ 提交未发生时计数器必须保持 due，否则角色白等一整个阈值（默认 50 轮）"
    );
    assert_eq!(c.silent_rounds(&a), 2, "沉默轮数不该被失败路径改动");
}

/// 成功提交后必须恰好清一次，且不再重复调度。
#[test]
fn a_successful_submission_silences_exactly_once() {
    let (mut c, a) = due_after(2);

    c.record_write(&a); // queue.submit 返回 Ok

    assert_eq!(c.silent_rounds(&a), 0);
    assert!(!c.is_due(&a), "成功提交后不该再到期");

    // 再喂一轮：不该立刻又到期（清零而不是 threshold-1 的意义）
    c.observe_round([a.clone()]);
    assert!(
        !c.is_due(&a),
        "清零后一轮不该重新到期，否则是同一趟兜底跑两次"
    );
}

/// 失败若干轮后成功，应当收敛——失败期间不产生任何清零副作用。
#[test]
fn failures_then_success_converge() {
    let mut c = SelfWriteCounter::with_threshold(2);
    let a = id("char_00000113");

    for _ in 0..2 {
        c.observe_round([a.clone()]);
    }
    assert!(c.is_due(&a));

    // 连续三次"失败"：每次都不清零
    for _ in 0..3 {
        assert!(c.is_due(&a), "失败期间必须一直是 due");
    }

    // 配置修好了 → 成功提交
    c.record_write(&a);
    assert!(!c.is_due(&a));
}

/// 失败不能波及其他角色——别人的记忆不是你的替代品。
#[test]
fn one_characters_failure_does_not_silence_another() {
    let mut c = SelfWriteCounter::with_threshold(2);
    let talker = id("char_00000113");
    let quiet = id("char_00000116");

    for _ in 0..2 {
        c.observe_round([talker.clone(), quiet.clone()]);
    }
    assert!(c.is_due(&talker) && c.is_due(&quiet));

    // talker 成功提交并清零
    c.record_write(&talker);

    assert!(!c.is_due(&talker));
    assert!(
        c.is_due(&quiet),
        "⭐ 另一个角色仍应 due：别人的记忆不是它的替代品"
    );
}
