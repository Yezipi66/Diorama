//! 删一个世界：把这个 session 的全部行从库里删掉（#54）。
//!
//! # 和删卡的区别
//!
//! 删卡（[`super::cast_removal`]）是「把一个人从**所有世界**里撤下」；这里是
//! 「把**一个世界**整个删掉」。两者都只动「现在存在」的行，都不动台词本身的
//! 历史之外的东西 —— 但删世界的范围大得多，因为这个世界的一切都随它走。
//!
//! # 一个事务，按依赖顺序
//!
//! issue 要求单事务。SQLite 的外键不是全部 `CASCADE`，有几条是 `RESTRICT`，
//! 顺序错了事务会直接失败：
//!
//! ```text
//! semantic_mappings  ← revisions 的向量载荷，revision_id 外键
//! revisions          ← memory 外键 → memories
//! archive_counts     ← memory 外键 → memories
//! proposals          ← 先于 batches（见下）
//! batches            ← 现在没有 proposal 指着它们了
//! memories
//! turns
//! 其余按 session 列删的表
//! sessions           ← 最后，它是「这个世界存在」的最后一句话
//! ```
//!
//! **`proposals` 必须在 `batches` 之前**，不是反过来。`proposals.batch` 是
//! `ON DELETE RESTRICT`，意思是「还有 proposal 指着它时删 batch 会被拒绝」
//! —— 所以要先摘掉引用方。这一条最初写反了，造出真实的 batch+proposal 之后
//! 立刻报 `FOREIGN KEY constraint failed`。
//!
//! # 不删的东西，以及为什么
//!
//! | 表 | 为什么留着 |
//! |---|---|
//! | `card_revisions` | 角色卡的历史**跨世界共享**，issue 明说「角色卡不动」 |
//! | `lore_revisions` | schema 注释原文：「lorebook itself is not per-session — two people in one room read the same laws」 |
//! | `id_counters` | 全局 id 计数器；删了会让新记忆的 id 撞上旧 id |
//! | `force_keys` | 幂等重放缓存。删了只会让重复请求重新执行，而重跑也写不回已删的 scope。key 是长度前缀格式（`self_write/1:{len}:{session}:...`），按它解析 session 会引入脆弱字符串逻辑 —— 不值 |
//! | `map_states` / `pending_map_changes` | 见下 |
//!
//! # 地图两张表：本次不删
//!
//! 它们**没有 `session` 列**，且写入函数（`insert_map_state` /
//! `add_pending_map_change`）在生产代码里零调用点 —— 地图功能是未接线的半成品，
//! 表里正常是空的。
//!
//! 所有者已裁决「一个世界一张地图」（#60），那需要给两张表加 `session` 列并重建
//! 主键 —— 是 schema 变更，不在本 issue 做。**这是「当前无数据可删」的结论，
//! 不是「设计上属于全局」的结论**：等 #60 落地，这里要补上删除逻辑，否则删世界
//! 会留下孤儿地图。#60 已经写明这一点。
//!
//! # 向量文件
//!
//! 这里只删 `semantic_mappings` 的行，**不删向量文件**。原因：向量持久化在生产
//! 里还没有接线（`FilesystemVectorPayloadStore` 零构造点，检索靠现场算
//! embedding），所以现在不存在需要删的文件。#61 会把 payload 按 session 隔离，
//! 那时删世界 = 删一个目录。
//!
//! 这一点必须写清楚，因为它意味着：**本函数返回成功，不等于磁盘上没有任何这个
//! 世界的东西**。等 #61 落地，调用方要补一步删目录。

use rusqlite::params;

use super::{SqliteCharacterMemoryRepository, StoreError};

/// 删一个世界删掉了什么，按表计数。
///
/// 计数给调用方写日志、给测试断言用。全零是合法结果（这个世界从没说过话），
/// 但 `session_row` 会告诉调用方「连 `sessions` 行都没有」——那是「这个世界
/// 本来就不存在」，和「存在但没数据」是两件事。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionRemoval {
    /// `sessions` 表删掉的行数。0 表示这个世界本来就不存在。
    pub session_row: usize,
    /// `turns` 删掉的行数（台词数）。
    pub turns: usize,
    /// `memories` 删掉的行数。
    pub memories: usize,
    /// `revisions` 删掉的行数（靠 memory 外键反查）。
    pub revisions: usize,
    /// `proposals` 删掉的行数。
    pub proposals: usize,
    /// 其余按 session 列删的表加起来。
    pub other_rows: usize,
}

impl SessionRemoval {
    /// 这个函数到底删没删掉东西。
    #[must_use]
    pub fn removed_anything(&self) -> bool {
        self.session_row > 0
            || self.turns > 0
            || self.memories > 0
            || self.revisions > 0
            || self.proposals > 0
            || self.other_rows > 0
    }
}

/// Remove one world's vector-payload directory after its rows are gone (#61).
///
/// Failures are swallowed on purpose, and that is not laziness: the caller has
/// already committed, so the world's database rows are gone and the only thing
/// this can affect is a directory nobody will read again. A failure here leaves
/// an orphan directory on disk — a leak the next `bind_session_payload_root`
/// will reuse — and there is no caller that could act on the error, because
/// `delete_session` has already succeeded from the caller's point of view.
///
/// The reverse ordering (report the failure, or roll the database back) is not
/// available: SQLite committed first.
fn remove_session_payload_dir(repo: &SqliteCharacterMemoryRepository, session: &str) {
    let Ok(root) = repo.session_payload_root(session) else {
        // A session that is not a single path component can never have had a
        // payload root of its own, so there is nothing to remove.
        return;
    };
    if root.exists() {
        let _ = std::fs::remove_dir_all(&root);
    }
}

impl SqliteCharacterMemoryRepository {
    /// 删掉 `session` 这个世界的全部数据，一个事务。
    ///
    /// `delete_memories = false` 时只删 `sessions` 行（以及把世界从列表里摘掉
    /// 所需的最小改动），记忆、台词、状态全部留着 —— 那是设置页开关关掉时的
    /// 行为。
    ///
    /// # 调用方必须做的前置动作
    ///
    /// **先停掉这个世界的对话进程。** 它还活着时会把行再写回来
    /// （`save_character_state` 是 upsert），删完等于没删。顺序照
    /// `delete_character`：**停 → 删 → 需要时重启**。
    ///
    /// # 不可重入的边界
    ///
    /// 事务提交后，`sessions` 行就没了。再调一次会得到 `session_row = 0` 和全零
    /// 计数 —— 幂等，不报错。
    pub fn delete_session(
        &self,
        session: &str,
        delete_memories: bool,
    ) -> Result<SessionRemoval, StoreError> {
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = SessionRemoval::default();

        if !delete_memories {
            // 开关关掉：只把这个世界从列表里摘掉。
            //
            // 留下的是「有数据但没有 sessions 行」的世界 —— 列表读
            // `sessions` ∪ 有台词的世界（`summarize_sessions`），所以它仍会以
            // 「无名世界」出现。这是开关语义的直接后果，不是 bug：用户选择
            // 「只删对话」，那台词就还在，而台词在世界就在。
            let n = tx
                .execute("DELETE FROM sessions WHERE session = ?1", params![session])
                .map_err(|e| StoreError::Sqlite(format!("delete sessions: {e}")))?;
            out.session_row = n;
            tx.commit()
                .map_err(|e| StoreError::Sqlite(e.to_string()))?;
            return Ok(out);
        }

        // -- 1. 先算出这个世界有哪些 memory / revision，供后面按 id 删 ------
        //
        // 存进临时表而不是读进一个 Vec：一个世界可能有几万条记忆，把它们全部
        // 搬进内存再拼 `IN (?,?,...)` 既慢又会在 SQLite 的参数上限（32766）
        // 上翻车。临时表让后面每一步都是 `WHERE id IN (SELECT ...)`。
        //
        // 两条 INSERT 都带参数，所以不能用 `execute_batch`（它不接受参数）。
        tx.execute_batch(
            "CREATE TEMP TABLE _doomed_memories (id TEXT PRIMARY KEY);
             CREATE TEMP TABLE _doomed_revisions (id TEXT PRIMARY KEY);",
        )
        .map_err(|e| StoreError::Sqlite(format!("create doomed-id tables: {e}")))?;
        tx.execute(
            "INSERT INTO _doomed_memories SELECT id FROM memories WHERE session = ?1",
            params![session],
        )
        .map_err(|e| StoreError::Sqlite(format!("fill doomed memories: {e}")))?;
        tx.execute(
            "INSERT INTO _doomed_revisions
                SELECT r.id FROM revisions r JOIN _doomed_memories m ON r.memory = m.id",
            [],
        )
        .map_err(|e| StoreError::Sqlite(format!("fill doomed revisions: {e}")))?;

        // -- 2. 按依赖顺序删 ------------------------------------------------
        //
        // 每一步的错误都带上表名：事务失败时唯一能定位问题的是「哪张表」。
        let run = |tx: &rusqlite::Transaction<'_>, label: &str, sql: &str| -> Result<usize, StoreError> {
            tx.execute(sql, params![session])
                .map_err(|e| StoreError::Sqlite(format!("delete {label}: {e}")))
        };

        // proposals 先于 batches。
        //
        // `proposals.batch` 是 `REFERENCES batches(id) ON DELETE RESTRICT` ——
        // RESTRICT 的意思是「还有 proposal 指着这个 batch 时，删 batch 被拒绝」。
        // 所以顺序必须是**先删 proposal，再删 batch**。
        //
        // `tmp/task54_tables.md` 这一条写反了（写的是「必须先删 batches 再删
        // proposals」），而那正是本节最早版本的实现 —— 造出真实的
        // batch+proposal 之后立刻报 `FOREIGN KEY constraint failed`。留着这段
        // 注释是因为「RESTRICT 所以要抢先删父表」是这个错误推论的原始形状。
        out.proposals = run(&tx, "proposals", "DELETE FROM proposals WHERE session = ?1")?;

        // 现在删「没有任何存活 proposal 指向」的 batch。
        //
        // 这个判据不区分世界，而这是对的：batch 本身没有 session 列，它属于
        // 谁只能由引用它的 proposal 决定。删掉本世界的 proposals 之后，剩下
        // 无人引用的 batch 有两种 —— 本世界的（该删）和本来就已经是孤儿的
        // （删了也无害，它们是已经没人读的遗留行）。
        //
        // 反过来「只删本世界的 batch」做不到：proposals 已经没了，那层信息
        // 也随之消失。所以顺序在这里比精确定位更重要。
        let orphaned_batches = tx
            .execute(
                "DELETE FROM batches WHERE id NOT IN (SELECT batch FROM proposals)",
                [],
            )
            .map_err(|e| StoreError::Sqlite(format!("delete orphaned batches: {e}")))?;
        out.other_rows += orphaned_batches;

        // 向量载荷的映射行：必须在 revisions 之前（revision_id 外键）。
        out.other_rows += tx
            .execute(
                "DELETE FROM semantic_mappings
                 WHERE revision_id IN (SELECT id FROM _doomed_revisions)",
                [],
            )
            .map_err(|e| StoreError::Sqlite(format!("delete semantic_mappings: {e}")))?;

        out.revisions = tx
            .execute(
                "DELETE FROM revisions WHERE id IN (SELECT id FROM _doomed_revisions)",
                [],
            )
            .map_err(|e| StoreError::Sqlite(format!("delete revisions: {e}")))?;

        out.other_rows += tx
            .execute(
                "DELETE FROM archive_counts WHERE memory IN (SELECT id FROM _doomed_memories)",
                [],
            )
            .map_err(|e| StoreError::Sqlite(format!("delete archive_counts: {e}")))?;

        out.proposals = run(&tx, "proposals", "DELETE FROM proposals WHERE session = ?1")?;
        out.memories = run(&tx, "memories", "DELETE FROM memories WHERE session = ?1")?;
        out.turns = run(&tx, "turns", "DELETE FROM turns WHERE session = ?1")?;

        // 其余按 session 列记的表。清单来自 `tmp/task54_tables.md`，逐张核对过
        // schema：每一张都有 session 列，且都属于这个世界。
        for (label, sql) in [
            ("changes", "DELETE FROM changes WHERE session = ?1"),
            (
                "extraction_watermarks",
                "DELETE FROM extraction_watermarks WHERE session = ?1",
            ),
            (
                "character_states",
                "DELETE FROM character_states WHERE session = ?1",
            ),
            (
                "marked_memories",
                "DELETE FROM marked_memories WHERE session = ?1",
            ),
            (
                "state_history",
                "DELETE FROM state_history WHERE session = ?1",
            ),
            (
                "character_relationships",
                "DELETE FROM character_relationships WHERE session = ?1",
            ),
            (
                "divergence_counters",
                "DELETE FROM divergence_counters WHERE session = ?1",
            ),
            (
                "retrieval_attributions",
                "DELETE FROM retrieval_attributions WHERE session = ?1",
            ),
            ("story_acts", "DELETE FROM story_acts WHERE session = ?1"),
            ("world_clock", "DELETE FROM world_clock WHERE session = ?1"),
            (
                "world_settlements",
                "DELETE FROM world_settlements WHERE session = ?1",
            ),
            (
                "turn_visibility",
                "DELETE FROM turn_visibility WHERE session = ?1",
            ),
            ("role_worlds", "DELETE FROM role_worlds WHERE session = ?1"),
            (
                "lore_replay_flags",
                "DELETE FROM lore_replay_flags WHERE session = ?1",
            ),
            (
                "unanswered_user_turns",
                "DELETE FROM unanswered_user_turns WHERE session = ?1",
            ),
        ] {
            out.other_rows += run(&tx, label, sql)?;
        }

        // sessions 最后：它是「这个世界存在」的最后一句话。放在最后意味着事务
        // 中途失败时，世界仍然存在（半删但可见），而不是存着一堆没有名字的行。
        out.session_row = run(&tx, "sessions", "DELETE FROM sessions WHERE session = ?1")?;

        tx.execute_batch("DROP TABLE IF EXISTS _doomed_memories; DROP TABLE IF EXISTS _doomed_revisions;")
            .map_err(|e| StoreError::Sqlite(format!("drop temp tables: {e}")))?;

        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;

        // -- 3. 事务提交之后，才动这个世界的向量载荷目录（#61）------------
        //
        // 顺序是刻意的：目录在库外，删目录这一步没有事务可回滚。放在
        // commit 之前的话，一次 `delete semantic_mappings` 失败会让整个事务
        // 回滚，而目录已经没了 —— 下一次重新发布会写回一份，但中间这段
        // 时间里「库里说没有，磁盘上也没有」对不上，且重新发布的文件不是
        // 原来那份（校验和相同、mtime 不同）。commit 之后删，最坏情况是
        // 「库说没有、磁盘上还有一份没人读的目录」，那是泄漏不是损坏。
        //
        // `delete_memories = false` 时不删：那条路径根本没碰记忆和 revision，
        // 载荷仍属于这个世界，删了会让它在下一次发布前读不回自己的向量。
        if delete_memories {
            remove_session_payload_dir(self, session);
        }

        Ok(out)
    }
}
