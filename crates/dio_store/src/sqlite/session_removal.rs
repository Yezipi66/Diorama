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
//! | `map_states` / `pending_map_changes` | **v27 起已删**（见下） |
//!
//! # 地图两张表：随世界删
//!
//! `map_states` / `pending_map_changes` 现在有 `session` 列（v27，#60 把一个
//! 世界一张地图落了地），所以这里按 session 删。
//!
//! 本 issue 最初**不删**它们，理由是「没有 `session` 列，且写入函数
//! （`insert_map_state` / `add_pending_map_change`）在生产代码里零调用点」。
//! 那条理由描述的是当时为真的两个事实，但推出的结论错了：**没有列不等于设计上
//! 属于全局**。所有者裁决「一个世界一张地图」时，这两张表的归属就定了，缺的只是
//! schema。留着不删会在删世界后留下孤儿地图，而 #60 又明确说这里要补 —— 所以
//! #60 的分支直接基于本分支，一并改掉。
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
    /// `map_states` 删掉的行数（这个世界的领地/区域/场景）。
    pub map_states: usize,
    /// `pending_map_changes` 删掉的行数（还没批准的地图变更）。
    pub pending_map_changes: usize,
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
            || self.map_states > 0
            || self.pending_map_changes > 0
            || self.other_rows > 0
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
            tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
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
        let run =
            |tx: &rusqlite::Transaction<'_>, label: &str, sql: &str| -> Result<usize, StoreError> {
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
        // 删附件行之前先把文件路径收好：行一删，就再也不知道这些文件属于谁了。
        // 一个世界的贴图量级是几十张，直接读进 Vec 比临时表省事。
        let mut attachment_files: Vec<String> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT path FROM turn_attachments \
                     WHERE turn IN (SELECT id FROM turns WHERE session = ?1)",
                )
                .map_err(|e| StoreError::Sqlite(format!("read attachment paths: {e}")))?;
            let rows = stmt
                .query_map(params![session], |row| row.get::<_, String>(0))
                .map_err(|e| StoreError::Sqlite(format!("read attachment paths: {e}")))?;
            for row in rows {
                attachment_files.push(
                    row.map_err(|e| StoreError::Sqlite(format!("read attachment path: {e}")))?,
                );
            }
        }

        // 附件必须先于发言删：它没有 session 列，只能靠 `turn` 指回本世界的发言。
        // 顺序反了就会留下指向已不存在发言的孤儿行 —— 之后再无人能找出它们属于
        // 哪个世界。
        //
        // 不计入 `out`：附件是一条发言的一部分，删除回执里单独报「删了 N 张图」
        // 只会让人以为那是另一类实体。
        tx.execute(
            "DELETE FROM turn_attachments WHERE turn IN (SELECT id FROM turns WHERE session = ?1)",
            params![session],
        )
        .map_err(|e| StoreError::Sqlite(format!("delete turn_attachments: {e}")))?;
        //  v45：手改版本链。挂在行上，必须赶在行删掉之前按行找。
        tx.execute(
            "DELETE FROM turn_version_links WHERE old IN (SELECT id FROM turns WHERE session = ?1)",
            params![session],
        )
        .map_err(|e| StoreError::Sqlite(format!("delete turn_version_links: {e}")))?;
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
            //  v43：发言的私密记录（私语名单、心声读者）。
            (
                "turn_privacy",
                "DELETE FROM turn_privacy WHERE session = ?1",
            ),
            //  v44：章节、章节记忆来源、世界背景。
            (
                "chapter_turns",
                "DELETE FROM chapter_turns WHERE chapter IN (SELECT id FROM chapters WHERE session = ?1)",
            ),
            ("chapters", "DELETE FROM chapters WHERE session = ?1"),
            (
                "chapter_memories",
                "DELETE FROM chapter_memories WHERE session = ?1",
            ),
            ("world_settings", "DELETE FROM world_settings WHERE session = ?1"),
            //  v47：状态流水账（来源表先删，它没有 session 列）。
            (
                "state_journal_sources",
                "DELETE FROM state_journal_sources WHERE journal_id IN (SELECT id FROM state_journal WHERE session = ?1)",
            ),
            ("state_journal", "DELETE FROM state_journal WHERE session = ?1"),
        ] {
            out.other_rows += run(&tx, label, sql)?;
        }

        // 地图两张表（v27，#60）。单独立项计数而不是并进 `other_rows`：它们是
        // 这个世界的「地形」，删掉多少是世界有多大，和「顺手清掉的附属行」不是
        // 一回事。外键是 `ON DELETE CASCADE`，所以顺序在这里不构成约束 —— 但
        // 显式删仍然是必要的：CASCADE 只在 `sessions` 行被删时触发，而本函数在
        // `delete_memories = false` 的早退分支里就删了 `sessions`，那条路径上
        //  Cascade 会代为清理；这里两条路都写清楚，是为了读代码时不必去推外键。
        out.map_states = run(
            &tx,
            "map_states",
            "DELETE FROM map_states WHERE session = ?1",
        )?;
        out.pending_map_changes = run(
            &tx,
            "pending_map_changes",
            "DELETE FROM pending_map_changes WHERE session = ?1",
        )?;

        // sessions 最后：它是「这个世界存在」的最后一句话。放在最后意味着事务
        // 中途失败时，世界仍然存在（半删但可见），而不是存着一堆没有名字的行。
        out.session_row = run(&tx, "sessions", "DELETE FROM sessions WHERE session = ?1")?;

        tx.execute_batch(
            "DROP TABLE IF EXISTS _doomed_memories; DROP TABLE IF EXISTS _doomed_revisions;",
        )
        .map_err(|e| StoreError::Sqlite(format!("drop temp tables: {e}")))?;

        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;

        // 文件在**事务提交之后**删：事务里删文件，一旦回滚就删了不该删的东西；
        // 而提交之后再失败，留下的只是几个孤儿文件 —— 那个代价可以接受。
        //
        // 相对路径的基准与组装读图时一致：store 所在目录。
        if !attachment_files.is_empty() {
            let root = self
                .database_path()
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            for relative in &attachment_files {
                let path = root.join(relative);
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    // 文件本来就不在了（用户手工删过、上一次清理漏了）：不是错误。
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => eprintln!("⚠ 删除图片失败（{}）：{e}", path.display()),
                }
            }
        }

        Ok(out)
    }
}
