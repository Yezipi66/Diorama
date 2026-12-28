//! 删卡：把一个角色从**所有世界**里撤下（清单第 9 项）。
//!
//! 裁决原文：「删卡后从所有世界移除，`char_id` 留墓碑不复用」。
//!
//! 这里只管「移除」。三件事刻意**不做**，各有原因：
//!
//! * **不删台词。** `turns` 里他说过的话是这个世界已经发生的事。删了，别人
//!   的回应就成了对空气说话。
//!
//!   他的名字**不会**因此变成墓碑名：名字作为快照写在正文里
//!   （`{{char_00000001:苏晚}}`），所以那些台词里他仍然读作「苏晚」——
//!   一个离开了名册的人仍然读作**一个人**，不是一个陌生人，这正是这个形式
//!   带名字的原因（见 `dio_core::placeholder` 里 `resolve_name` 的注释）。
//!   墓碑名（「佚名者」，人侧；「查无此人」，模型侧）只在**没有名字快照**的
//!   地方出现：裸 id（`char_00000001`）、或占位符里没写名字。
//! * **不删 `state_history` / `turn_visibility`。** 两张都是只追加的审计记录，
//!   记的是「当时发生了什么、当时谁看得见」，不是「现在谁在」。
//! * **不删他自己的记忆。** 记忆删除带向量载荷，要走 [`DeletionGate`] 的
//!   「先库后文件」顺序（见 `tests/deletion_ordering.rs`）。那套机器由清单第
//!   12 项（删对话连记忆）一起做，做完后删卡复用它。在那之前留着无害：
//!   id 永不复用（`dio_app::cards::mint_id` 的水位只升不降），没有任何人能
//!   以这个 id 读到这些记忆。
//!
//! 删的是「他现在在这个世界里」的全部行：名册、他对别人的关系和别人对他的
//! 关系、长期评估计数、他对世界的认知、待重放的设定、还没被写入的记忆标记。
//! 一个事务里删完：一半在册一半不在的角色，下一次开局会被绑进世界却没有
//! 内心、没有关系，比两种干净状态都糟。
//!
//! [`DeletionGate`]: crate::payload::DeletionGate

use dio_core::session::CharacterId;
use rusqlite::params;

use super::{SqliteCharacterMemoryRepository, StoreError};

/// 删卡撤下了什么，按表计数。
///
/// 计数给调用方写日志、给测试断言用；全零是合法结果（这张卡从没进过任何世界）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CastRemoval {
    /// 出现过他的世界数（`character_states` 删掉的行数，一个世界一行）。
    pub worlds: usize,
    /// 关系行：他对别人的 + 别人对他的。
    pub relationships: usize,
    /// 其余按 (session, character) 记的运行时行：长期评估计数、角色认知、
    /// 待重放设定、未消费的记忆标记。
    pub other_rows: usize,
}

impl SqliteCharacterMemoryRepository {
    /// 把 `character` 从所有世界里撤下。详见模块文档。
    ///
    /// 不碰角色卡文件：卡在磁盘上，这一层不知道卡目录在哪。调用方的顺序应当是
    /// 「先停掉正在跑的对话 → 再调这里 → 最后删卡文件」：对话进程还活着时它会
    /// 把这一行再 upsert 回来（`save_character_state` 是 upsert）。
    pub fn remove_character_from_all_worlds(
        &self,
        character: &CharacterId,
    ) -> Result<CastRemoval, StoreError> {
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let id = character.as_str();
        let run = |sql: &str| -> Result<usize, StoreError> {
            tx.execute(sql, params![id])
                .map_err(|e| StoreError::Sqlite(format!("{sql}: {e}")))
        };

        let worlds = run("DELETE FROM character_states WHERE character = ?1")?;
        let relationships =
            run("DELETE FROM character_relationships WHERE owner = ?1 OR target = ?1")?;
        let mut other_rows = 0;
        for sql in [
            "DELETE FROM divergence_counters WHERE character = ?1",
            "DELETE FROM role_worlds WHERE character = ?1",
            "DELETE FROM lore_replay_flags WHERE character = ?1",
            "DELETE FROM marked_memories WHERE character = ?1 AND consumed = 0",
        ] {
            other_rows += run(sql)?;
        }
        //  v47：他名下的状态流水一并清掉 —— 不然之后删一句话，重算会把一个
        //  已经不在任何世界里的人写回名册。不计入 `other_rows`（那是运行时行）。
        for sql in [
            "DELETE FROM state_journal_sources WHERE journal_id IN (SELECT id FROM state_journal \
             WHERE (table_name = 'character_states' AND row_key = ?1) \
                OR (table_name = 'character_relationships' \
                    AND (substr(row_key, 1, length(?1) + 1) = ?1 || '/' \
                         OR substr(row_key, -(length(?1) + 1)) = '/' || ?1)))",
            "DELETE FROM state_journal \
             WHERE (table_name = 'character_states' AND row_key = ?1) \
                OR (table_name = 'character_relationships' \
                    AND (substr(row_key, 1, length(?1) + 1) = ?1 || '/' \
                         OR substr(row_key, -(length(?1) + 1)) = '/' || ?1))",
        ] {
            run(sql)?;
        }
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        Ok(CastRemoval {
            worlds,
            relationships,
            other_rows,
        })
    }
}
