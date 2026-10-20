//! 默认世界名「世界N」的唯一规则。
//!
//! 放在 `dio_core` 是因为四个地方必须用同一条规则，而它们分属不同 crate：
//!
//! | 处 | crate |
//! |---|---|
//! | 开局建行 `ensure_session_row` | `dio_app` |
//! | 会话列表无行兜底 `summarize_sessions` | `dio_app` |
//! | `append_turn` 无行兜底 | `dio_store` |
//! | v26 迁移 backfill（SQL，连续编号无空洞，与本规则等价） | `dio_store` |
//!
//! `dio_store` 不依赖 `dio_app`，两边都依赖 `dio_core`，所以规则在这里。

/// 下一个不撞名的默认世界名。
///
/// 返回「世界N」，N 是使 「世界N」 不在 `used` 中的**最小**正整数。
/// 从 1 开始线性扫描而不是 `count + 1`：删过世界后编号有空洞，`count + 1`
/// 会撞上还在的名字（世界1、世界3 → count+1 = 3）。名字数量级是几十到
/// 几百，线性扫描足够。
///
/// 用户自己起的名字（不是「世界N」形式）不占编号。结果永不为空。
pub fn next_world_name(used: &[String]) -> String {
    let mut n = 1usize;
    loop {
        let name = format!("世界{n}");
        if !used.iter().any(|u| u == &name) {
            return name;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::next_world_name;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_empty_store_gets_world_one() {
        assert_eq!(next_world_name(&[]), "世界1");
    }

    #[test]
    fn a_gap_left_by_a_deleted_world_is_reused_first() {
        assert_eq!(next_world_name(&names(&["世界1", "世界3"])), "世界2");
    }

    #[test]
    fn a_name_the_user_chose_does_not_take_a_number() {
        assert_eq!(next_world_name(&names(&["长安夜", "世界1"])), "世界2");
    }
}
