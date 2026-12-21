//! 界面上的「停止回复」：只取消这一轮，不结束对话。
//!
//! 和 [`crate::interrupt`]（终端 Ctrl-C）是两回事：那个靠信号，只在命令行里
//! 有意义；这个是宿主（Tauri 界面）直接调 [`request`]，对话线程在几个检查点上
//! 看到它，丢掉这一轮还没落库的回复，回到等待输入。
//!
//! 能停在哪：
//! - 正在流式输出的回复：断开连接（[`crate::chat::cancel_active_stream`]）；
//! - 429 等退避等待：分段睡，每 100ms 看一次；
//! - 两个人发言之间、导演选人之后：不再开始下一次请求。
//!
//! 停不住的：服务商不支持流式、走整段请求时，那一次 HTTP 只能等它回来，
//! 回来后结果作废。
//!
//! 一个进程同时只有一场对话，所以标志是进程级的；每一轮开始时由对话循环
//! [`clear`]，迟到的点击不会误伤下一轮。

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// 宿主的「停止」按钮。
pub fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
    crate::chat::cancel_active_stream();
}

/// 本轮是否已被要求停止（只看，不清）。
#[must_use]
pub fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

/// 回到等待输入时清掉。
pub fn clear() {
    REQUESTED.store(false, Ordering::SeqCst);
}

/// 可被打断的睡眠。返回 `true` 表示是被停止打断的。
pub fn sleep(total: Duration) -> bool {
    let deadline = Instant::now() + total;
    loop {
        if requested() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(100)));
    }
}

/// 对话流里提示用户的那一行。
pub const CANCELLED_LINE: &str = "（已停止本轮回复）";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_returns_early_once_requested_and_clear_resets() {
        clear();
        assert!(!sleep(Duration::from_millis(10)));
        request();
        let started = Instant::now();
        assert!(sleep(Duration::from_secs(5)));
        assert!(started.elapsed() < Duration::from_secs(1));
        clear();
        assert!(!requested());
    }
}
