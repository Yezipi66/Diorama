//! 图片附件：一条发言带了哪几张图（v42）。
//!
//! # 只做三件事
//!
//! 写、按一条发言读、按一批发言读。**不做**「按角色读」「按场景读」—— 附件的
//! 可见性由所属发言决定（`judge_turns` 那道闸），这里再开一个入口就是第二套
//! 判定源，迟早与主路径分叉。
//!
//! # 路径为什么是相对的
//!
//! 世界目录会整体搬走（便携包、换机器、从备份恢复），绝对路径搬完就失效。相对
//! 路径 + 世界目录现算，才能跟着走。
//!
//! # 为什么没有外键
//!
//! `turns` 是软删除（`superseded_by` 标记），真正的删除只发生在删世界时。附件
//! 用 `ON DELETE CASCADE` 依赖 `turns.id` 的话，将来若有人硬删一行发言，附件会
//! 被静默带走 —— 与「记录不许撒谎」相反。删世界时由 `session_removal` 显式清理，
//! 那一步能报数。

use std::collections::HashMap;

use dio_core::transcript::{NewAttachment, TurnAttachment, TurnId};
use rusqlite::params;

use super::{SqliteCharacterMemoryRepository, StoreError};

fn row_to_attachment(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnAttachment> {
    Ok(TurnAttachment {
        turn: TurnId::new(row.get::<_, String>(0)?),
        ordinal: row.get::<_, i64>(1)?.max(0) as u32,
        path: row.get(2)?,
        sha256: row.get(3)?,
        media_type: row.get(4)?,
        width: row.get::<_, i64>(5)?.max(0) as u32,
        height: row.get::<_, i64>(6)?.max(0) as u32,
    })
}

/// 在已有事务里写附件行，`next` 是这条发言的下一个 `ordinal`。
///
/// 抽出来是因为有两个写入方：单独补附件（`attach_to_turn`），和「发言 + 附件」
/// 同一个事务（`append_turn_with_attachments`）。两处各写一份 SQL 迟早分叉 ——
/// 分叉的表现是同一句话里的图顺序在一处对、另一处错。
pub(super) fn insert_rows(
    tx: &rusqlite::Transaction<'_>,
    turn: &TurnId,
    items: &[NewAttachment],
    next: i64,
) -> Result<(), StoreError> {
    for (offset, item) in items.iter().enumerate() {
        tx.execute(
            "INSERT INTO turn_attachments (turn, ordinal, path, sha256, media_type, width, height) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                turn.as_str(),
                next + offset as i64,
                item.path,
                item.sha256,
                item.media_type,
                item.width as i64,
                item.height as i64,
            ],
        )
        .map_err(|e| StoreError::Sqlite(format!("attach image: {e}")))?;
    }
    Ok(())
}

/// 把一条发言的附件**复制**到另一条上（同一事务）。
///
/// 用在「换行不换话」的地方：`/retry`、`/edit` 会为改写的文案铸一行新 id，而
/// 那句话并没有变 —— 图属于那句话，不属于那一行的 id。不复制的话，用户重答一次，
/// 他贴的图就没了：新行没有附件，旧的挂在一条已经作废的行上。
pub(super) fn copy_rows(
    tx: &rusqlite::Transaction<'_>,
    from: &TurnId,
    to: &TurnId,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO turn_attachments (turn, ordinal, path, sha256, media_type, width, height) \
         SELECT ?2, ordinal, path, sha256, media_type, width, height \
         FROM turn_attachments WHERE turn = ?1 ORDER BY ordinal",
        params![from.as_str(), to.as_str()],
    )
    .map_err(|e| StoreError::Sqlite(format!("copy attachments: {e}")))?;
    Ok(())
}

impl SqliteCharacterMemoryRepository {
    /// 给一条发言追加若干张图，返回写入后的完整列表（含本次追加的）。
    ///
    /// `ordinal` 从这条发言现有的最大值往后排：同一句话里先贴的图在前，顺序是
    /// 用户的意图，不能靠插入顺序或 id 排序去猜。
    pub fn attach_to_turn(
        &mut self,
        turn: &TurnId,
        items: &[NewAttachment],
    ) -> Result<Vec<TurnAttachment>, StoreError> {
        if items.is_empty() {
            return self.attachments_for_turn(turn);
        }
        let mut conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction()
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        let next: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(ordinal) + 1, 0) FROM turn_attachments WHERE turn = ?1",
                params![turn.as_str()],
                |row| row.get(0),
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;

        insert_rows(&tx, turn, items, next)?;
        tx.commit().map_err(|e| StoreError::Sqlite(e.to_string()))?;

        self.attachments_for_turn(turn)
    }

    /// 一条发言的全部附件，按 `ordinal` 升序。
    pub fn attachments_for_turn(&self, turn: &TurnId) -> Result<Vec<TurnAttachment>, StoreError> {
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut stmt = conn
            .prepare(
                "SELECT turn, ordinal, path, sha256, media_type, width, height \
                 FROM turn_attachments WHERE turn = ?1 ORDER BY ordinal",
            )
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let rows = stmt
            .query_map(params![turn.as_str()], row_to_attachment)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| StoreError::Sqlite(e.to_string()))?);
        }
        Ok(out)
    }

    /// 一批发言的附件，按发言分组。
    ///
    /// 组装一次请求要问几十条发言，逐条查会把「读附件」变成 N 次往返。这里一次
    /// 查完再分组；没有附件的发言**不出现在结果里**（空数组与「没查过」是两件事，
    /// 调用方用 `get` 就够）。
    pub fn attachments_for_turns(
        &self,
        turns: &[TurnId],
    ) -> Result<HashMap<String, Vec<TurnAttachment>>, StoreError> {
        let mut out: HashMap<String, Vec<TurnAttachment>> = HashMap::new();
        if turns.is_empty() {
            return Ok(out);
        }
        let conn = self.conn().map_err(|e| StoreError::Sqlite(e.to_string()))?;
        // 参数上限是 32766；一次组装的发言数远低于这个数，直接展开即可。
        let placeholders = std::iter::repeat_n("?", turns.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT turn, ordinal, path, sha256, media_type, width, height \
             FROM turn_attachments WHERE turn IN ({placeholders}) ORDER BY turn, ordinal"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        let ids: Vec<&str> = turns.iter().map(|t| t.as_str()).collect();
        let rows = stmt
            .query_map(rusqlite::params_from_iter(ids), row_to_attachment)
            .map_err(|e| StoreError::Sqlite(e.to_string()))?;
        for row in rows {
            let attachment = row.map_err(|e| StoreError::Sqlite(e.to_string()))?;
            out.entry(attachment.turn.as_str().to_string())
                .or_default()
                .push(attachment);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::memory::SourceType;
    use dio_core::session::{CharacterId, SessionId};
    use dio_core::transcript::{NewTurn, TranscriptStore};
    use tempfile::tempdir;

    const SESSION: &str = "story_00000001";
    const SPEAKER: &str = "char_00000001";

    fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("memory.db");
        (
            SqliteCharacterMemoryRepository::open(&path).expect("store"),
            dir,
        )
    }

    fn a_turn(repo: &mut SqliteCharacterMemoryRepository, body: &str) -> TurnId {
        repo.append_turn(
            NewTurn::new(
                SessionId::new(SESSION),
                CharacterId::new(SPEAKER),
                SourceType::UserMessage,
                body,
            )
            .expect("valid turn"),
        )
        .expect("append")
    }

    fn image(path: &str) -> NewAttachment {
        NewAttachment {
            path: path.to_string(),
            sha256: format!("sha-{path}"),
            media_type: "image/png".to_string(),
            width: 640,
            height: 480,
        }
    }

    #[test]
    fn attachments_come_back_in_the_order_they_were_attached() {
        let (mut r, _dir) = repo();
        let turn = a_turn(&mut r, "看看这两张");

        r.attach_to_turn(&turn, &[image("a.png"), image("b.png")])
            .expect("attach");

        let got = r.attachments_for_turn(&turn).expect("read");
        assert_eq!(
            got.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(),
            vec!["a.png", "b.png"],
            "先贴的在前"
        );
        assert_eq!(got[0].ordinal, 0);
        assert_eq!(got[1].ordinal, 1);
        assert_eq!(got[0].width, 640);
    }

    #[test]
    fn attaching_twice_appends_instead_of_overwriting() {
        let (mut r, _dir) = repo();
        let turn = a_turn(&mut r, "第一张");
        r.attach_to_turn(&turn, &[image("a.png")]).expect("first");

        let all = r.attach_to_turn(&turn, &[image("b.png")]).expect("second");
        assert_eq!(
            all.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(),
            vec!["a.png", "b.png"],
            "第二次追加不能把第一次覆盖掉"
        );
    }

    #[test]
    fn a_turn_without_images_reads_back_empty() {
        let (mut r, _dir) = repo();
        let turn = a_turn(&mut r, "没有图");
        assert!(r.attachments_for_turn(&turn).expect("read").is_empty());
    }

    #[test]
    fn the_batch_read_groups_by_turn_and_omits_empty_ones() {
        let (mut r, _dir) = repo();
        let with = a_turn(&mut r, "带图");
        let without = a_turn(&mut r, "不带图");
        r.attach_to_turn(&with, &[image("a.png")]).expect("attach");

        let map = r
            .attachments_for_turns(&[with.clone(), without.clone()])
            .expect("batch");
        assert_eq!(map.len(), 1, "没有附件的发言不出现");
        assert_eq!(map.get(with.as_str()).map(Vec::len), Some(1));
        assert_eq!(map.get(without.as_str()), None);
    }

    /// 发言与附件同一个事务：写下去之后两者都在，且轮次只有一条。
    #[test]
    fn a_turn_and_its_images_land_together() {
        let (mut r, _dir) = repo();
        let turn = r
            .append_turn_with_attachments(
                NewTurn::new(
                    SessionId::new(SESSION),
                    CharacterId::new("user_00000001"),
                    SourceType::UserMessage,
                    "看看这两张",
                )
                .expect("valid turn"),
                &[image("a.png"), image("b.png")],
            )
            .expect("append with images");

        let images = r.attachments_for_turn(&turn).expect("read");
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].ordinal, 0, "顺序从 0 开始");
        assert_eq!(images[1].ordinal, 1);

        // 轮次只有一条：附件不是第二条发言。
        let recent = r
            .recent_turns(&SessionId::new(SESSION), 10)
            .expect("recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id.as_str(), turn.as_str());
    }

    /// 不带附件时与普通 append 等价 —— 现有路径逐字不变。
    #[test]
    fn appending_without_images_is_the_plain_append() {
        let (mut r, _dir) = repo();
        let turn = r
            .append_turn_with_attachments(
                NewTurn::new(
                    SessionId::new(SESSION),
                    CharacterId::new("user_00000001"),
                    SourceType::UserMessage,
                    "没有图",
                )
                .expect("valid turn"),
                &[],
            )
            .expect("append");
        assert!(r.attachments_for_turn(&turn).expect("read").is_empty());
    }

    #[test]
    fn attaching_nothing_changes_nothing() {
        let (mut r, _dir) = repo();
        let turn = a_turn(&mut r, "空");
        let got = r.attach_to_turn(&turn, &[]).expect("no-op");
        assert!(got.is_empty());
    }
}
