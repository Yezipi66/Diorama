//! 章节（v44）：用户给故事分的章 / 节 / 小节，以及「世界」层面的背景图。
//!
//! # 章节是用户语义，簇是内部语义
//!
//! 章节由用户多选消息建成，可以不连续，也不必与簇对齐。簇只拿来回答两件事：
//! 这一章有谁出场（[`SqliteCharacterMemoryRepository::chapter_cast`]），以及
//! 「点一个角色，看 TA 在这些章节里参与过的对话」（[`SqliteCharacterMemoryRepository::character_lines`]）。
//!
//! # 规则
//!
//! - 三级：1 = 章，2 = 节，3 = 小节。**不许跳级**：节的上级必须是章，小节的上级必须是节。
//! - 下级只能取上级已经包含的消息。
//! - 同一级里一句话只属于一个章节（同级不重叠）。
//!
//! # 引用的是哪一句
//!
//! `chapter_turns` 记的是建章那一刻选中的行 id。之后这句话被编辑、重新生成、
//! 切换版本，行 id 会换；读的时候沿版本链（[`super::transcript::version_groups`]）
//! 找到这句话**现在**的那一版。整串都被撤回了的，读时不再列出。
//!
//! # 原文已改动
//!
//! 「依据」是这一章现在读到的全部原文的指纹。保存摘要时记一份，写入记忆时记一份；
//! 读的时候重算，不相等就是「原文已改动」。不靠在编辑路径上打标记 —— 那样每条
//! 改文案的路都得记得去标，漏一条就再也发现不了。
//!
//! # 记忆的来源
//!
//! `chapter_memories` 一行 = 一条记忆是因为哪一章、以哪种方式写的。重新写入时据此
//! 找到上次写的那几条去**更新**，而不是再写一批。统一写入（上帝视角）的记忆带
//! `mode = 'unified'`，只有它们能批量编辑。

use std::collections::{BTreeSet, HashMap, HashSet};

use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::TurnId;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::journal_world::T_CHAPTERS;
use super::state_journal::{self, Captured, StateSource};
use super::transcript::{session_version_rows, version_groups};
use super::{SqliteCharacterMemoryRepository, StoreError};

/// 写入前读下这一场全部章节（v49 记账）：收窄范围、删除会连带动到下级，按变化记账。
fn capture_chapters(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
) -> Result<Vec<Captured>, StoreError> {
    let ids: Vec<String> = {
        let mut stmt = tx
            .prepare("SELECT id FROM chapters WHERE session = ?1")
            .map_err(se)?;
        let rows = stmt
            .query_map(params![session], |r| r.get::<_, String>(0))
            .map_err(se)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(se)?;
        rows
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(state_journal::capture_row(tx, session, T_CHAPTERS, &id).map_err(se)?);
    }
    Ok(out)
}

/// 章节的写入全部出自主人（建、改名、圈话、确认摘要、删除）：记 `user`，删除对话
/// 不撤，但它挡住撤回（契约 §5.3）。现在没有由发言产生的章节写入。
fn commit_chapters(
    tx: &rusqlite::Transaction<'_>,
    session: &str,
    captured: Vec<Captured>,
) -> Result<(), StoreError> {
    state_journal::commit(tx, session, captured, &StateSource::user()).map_err(se)?;
    Ok(())
}

fn se<E: std::fmt::Display>(e: E) -> StoreError {
    StoreError::Sqlite(e.to_string())
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

/// 章节的层级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChapterLevel {
    /// 章
    Chapter = 1,
    /// 节
    Section = 2,
    /// 小节
    Subsection = 3,
}

impl ChapterLevel {
    /// 存储里的数字。
    pub fn as_i64(self) -> i64 {
        self as i64
    }

    /// 从存储里的数字读回。
    pub fn from_i64(n: i64) -> Option<Self> {
        match n {
            1 => Some(Self::Chapter),
            2 => Some(Self::Section),
            3 => Some(Self::Subsection),
            _ => None,
        }
    }
}

/// 记忆是以哪种方式从一章写出来的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChapterMemoryMode {
    /// 各自写入：按每个角色自己的视角提取。
    Each,
    /// 统一写入：上帝视角的一整条。
    Unified,
}

impl ChapterMemoryMode {
    /// 存储里的词。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Each => "each",
            Self::Unified => "unified",
        }
    }

    /// 从存储里的词读回。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "each" => Some(Self::Each),
            "unified" => Some(Self::Unified),
            _ => None,
        }
    }
}

/// 读出来的一个章节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub id: String,
    pub session: SessionId,
    pub level: ChapterLevel,
    /// 上级章节 id；章为空串。
    pub parent: String,
    pub title: String,
    pub summary: String,
    /// 这一章现在读到的每句话（现行版本的行 id），按故事顺序。
    pub turns: Vec<TurnId>,
    /// 第一句话的 seq（排序用）；一句都不剩时为 `None`。
    pub first_seq: Option<i64>,
    /// 原文在摘要保存之后变过（从未保存过摘要时为 `false`）。
    pub summary_stale: bool,
    /// 原文在记忆写入之后变过（从未写过记忆时为 `false`）。
    pub memory_stale: bool,
    /// 有没有从这一章写出过记忆。
    pub has_memories: bool,
}

/// 一条「这条记忆来自哪一章」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterMemoryLink {
    pub memory: String,
    pub chapter: String,
    pub character: CharacterId,
    pub mode: ChapterMemoryMode,
    /// 写的时候有没有把心声、私语一起算进去（只对统一写入有意义）。
    pub include_private: bool,
}

/// 章节里的一句话（给阅读和写入用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterLine {
    pub turn: TurnId,
    pub seq: i64,
    pub speaker: CharacterId,
    pub body: String,
    pub cluster: String,
}

/// 一句话的版本链信息：任意一版的 id → 现行那一版（id, seq, body）。
struct Resolver {
    current_of: HashMap<String, Option<(String, i64, String)>>,
}

impl Resolver {
    fn load(conn: &rusqlite::Connection, session: &str) -> Result<Self, StoreError> {
        let rows = session_version_rows(conn, session, false).map_err(se)?;
        let mut current_of = HashMap::new();
        for group in version_groups(&rows) {
            let current = group
                .iter()
                .find(|r| r.superseded_by.is_empty())
                .map(|r| (r.id.clone(), r.seq, r.body.clone()));
            for r in &group {
                current_of.insert(r.id.clone(), current.clone());
            }
        }
        Ok(Self { current_of })
    }

    /// 选中的这一句现在是哪一行；整串撤回了为 `None`。
    fn current(&self, turn: &str) -> Option<&(String, i64, String)> {
        self.current_of.get(turn).and_then(Option::as_ref)
    }

    /// 一组存下来的行 id → 现行版本，去重，按 seq 排。
    fn resolve(&self, stored: &[String]) -> Vec<(String, i64, String)> {
        let mut seen = HashSet::new();
        let mut out: Vec<(String, i64, String)> = stored
            .iter()
            .filter_map(|t| self.current(t).cloned())
            .filter(|(id, _, _)| seen.insert(id.clone()))
            .collect();
        out.sort_by_key(|(_, seq, _)| *seq);
        out
    }
}

/// 原文指纹：每句「行 id + 正文」按顺序拼起来的 FNV-1a。
fn basis_of(lines: &[(String, i64, String)]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for (id, _, body) in lines {
        for byte in id.bytes().chain([0u8]).chain(body.bytes()).chain([1u8]) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

struct RawChapter {
    id: String,
    session: String,
    level: i64,
    parent: String,
    title: String,
    summary: String,
    summary_basis: String,
    memory_basis: String,
}

fn raw_chapter(conn: &rusqlite::Connection, id: &str) -> Result<RawChapter, StoreError> {
    conn.query_row(
        "SELECT id, session, level, parent, title, summary, summary_basis, memory_basis \
         FROM chapters WHERE id = ?1",
        params![id],
        |r| {
            Ok(RawChapter {
                id: r.get(0)?,
                session: r.get(1)?,
                level: r.get(2)?,
                parent: r.get(3)?,
                title: r.get(4)?,
                summary: r.get(5)?,
                summary_basis: r.get(6)?,
                memory_basis: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(se)?
    .ok_or_else(|| invalid(format!("unknown chapter {id}")))
}

fn stored_turns(conn: &rusqlite::Connection, chapter: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn
        .prepare("SELECT turn FROM chapter_turns WHERE chapter = ?1")
        .map_err(se)?;
    let rows = stmt
        .query_map(params![chapter], |r| r.get::<_, String>(0))
        .map_err(se)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(se)?;
    Ok(rows)
}

/// 检查一组将要写进某章节的消息合不合规，返回它们的现行版本 id。
fn validate_turns(
    conn: &rusqlite::Connection,
    resolver: &Resolver,
    session: &str,
    level: ChapterLevel,
    parent: &str,
    turns: &[TurnId],
    exclude_chapter: Option<&str>,
) -> Result<Vec<String>, StoreError> {
    if turns.is_empty() {
        return Err(invalid("a chapter needs at least one line"));
    }
    let mut chosen: Vec<String> = Vec::new();
    for turn in turns {
        let Some((current, _, _)) = resolver.current(turn.as_str()) else {
            return Err(invalid(format!(
                "line {} is not part of this story (or was withdrawn)",
                turn.as_str()
            )));
        };
        if !chosen.contains(current) {
            chosen.push(current.clone());
        }
    }

    //  不许跳级：上级必须恰好高一级，且下级只取上级里的话。
    match level {
        ChapterLevel::Chapter => {
            if !parent.is_empty() {
                return Err(invalid("a chapter has no parent"));
            }
        }
        ChapterLevel::Section | ChapterLevel::Subsection => {
            if parent.is_empty() {
                return Err(invalid("a section needs its parent"));
            }
            let up = raw_chapter(conn, parent)?;
            if up.session != session {
                return Err(invalid("the parent belongs to another story"));
            }
            if up.level != level.as_i64() - 1 {
                return Err(invalid("levels may not be skipped"));
            }
            let parent_lines: HashSet<String> = resolver
                .resolve(&stored_turns(conn, parent)?)
                .into_iter()
                .map(|(id, _, _)| id)
                .collect();
            if let Some(stray) = chosen.iter().find(|t| !parent_lines.contains(*t)) {
                return Err(invalid(format!("line {stray} is not inside the parent")));
            }
        }
    }

    //  同级不重叠。
    let mut stmt = conn
        .prepare(
            "SELECT ct.turn, c.id FROM chapter_turns ct JOIN chapters c ON c.id = ct.chapter \
             WHERE c.session = ?1 AND c.level = ?2",
        )
        .map_err(se)?;
    let taken = stmt
        .query_map(params![session, level.as_i64()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(se)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(se)?;
    let mut taken_now: HashSet<String> = HashSet::new();
    for (turn, owner) in taken {
        if Some(owner.as_str()) == exclude_chapter {
            continue;
        }
        if let Some((current, _, _)) = resolver.current(&turn) {
            taken_now.insert(current.clone());
        }
    }
    if let Some(clash) = chosen.iter().find(|t| taken_now.contains(*t)) {
        return Err(invalid(format!(
            "line {clash} already belongs to another chapter of the same level"
        )));
    }
    Ok(chosen)
}

fn mint_chapter_id(conn: &rusqlite::Connection, prefix: &str) -> Result<String, StoreError> {
    let next: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(rowid), 0) + 1 FROM chapters",
            [],
            |r| r.get(0),
        )
        .map_err(se)?;
    Ok(format!("{prefix}CH-{next}"))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SqliteCharacterMemoryRepository {
    /// 建一个章节。返回它的 id。
    pub fn create_chapter(
        &mut self,
        session: &SessionId,
        level: ChapterLevel,
        parent: &str,
        title: &str,
        turns: &[TurnId],
    ) -> Result<String, StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let resolver = Resolver::load(&tx, session.as_str())?;
        let chosen = validate_turns(&tx, &resolver, session.as_str(), level, parent, turns, None)?;
        let id = mint_chapter_id(&tx, &self.prefix)?;
        tx.execute(
            "INSERT INTO chapters (id, session, level, parent, title, summary, summary_basis, \
             memory_basis, created_at) VALUES (?1, ?2, ?3, ?4, ?5, '', '', '', ?6)",
            params![
                id,
                session.as_str(),
                level.as_i64(),
                parent,
                title.trim(),
                now_secs()
            ],
        )
        .map_err(se)?;
        for turn in &chosen {
            tx.execute(
                "INSERT OR IGNORE INTO chapter_turns (chapter, turn) VALUES (?1, ?2)",
                params![id, turn],
            )
            .map_err(se)?;
        }
        commit_chapters(
            &tx,
            session.as_str(),
            vec![state_journal::created_row(T_CHAPTERS, &id)],
        )?;
        tx.commit().map_err(se)?;
        Ok(id)
    }

    /// 章节属于哪个世界。
    pub fn chapter_session(&self, chapter: &str) -> Result<SessionId, StoreError> {
        let conn = self.conn().map_err(se)?;
        Ok(SessionId::new(raw_chapter(&conn, chapter)?.session))
    }

    /// 改标题。
    pub fn rename_chapter(&mut self, chapter: &str, title: &str) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let session: Option<String> = tx
            .query_row(
                "SELECT session FROM chapters WHERE id = ?1",
                params![chapter],
                |r| r.get(0),
            )
            .optional()
            .map_err(se)?;
        let Some(session) = session else {
            return Err(invalid(format!("unknown chapter {chapter}")));
        };
        let captured =
            state_journal::capture_row(&tx, &session, T_CHAPTERS, chapter).map_err(se)?;
        tx.execute(
            "UPDATE chapters SET title = ?2 WHERE id = ?1",
            params![chapter, title.trim()],
        )
        .map_err(se)?;
        commit_chapters(&tx, &session, vec![captured])?;
        tx.commit().map_err(se)?;
        Ok(())
    }

    /// 重新选这一章包含哪些话。下级里超出新范围的话一并移出。
    pub fn set_chapter_turns(&mut self, chapter: &str, turns: &[TurnId]) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let raw = raw_chapter(&tx, chapter)?;
        let level = ChapterLevel::from_i64(raw.level).ok_or_else(|| invalid("bad level"))?;
        let resolver = Resolver::load(&tx, &raw.session)?;
        let chosen = validate_turns(
            &tx,
            &resolver,
            &raw.session,
            level,
            &raw.parent,
            turns,
            Some(chapter),
        )?;
        let captured = capture_chapters(&tx, &raw.session)?;
        tx.execute(
            "DELETE FROM chapter_turns WHERE chapter = ?1",
            params![chapter],
        )
        .map_err(se)?;
        for turn in &chosen {
            tx.execute(
                "INSERT OR IGNORE INTO chapter_turns (chapter, turn) VALUES (?1, ?2)",
                params![chapter, turn],
            )
            .map_err(se)?;
        }
        //  下级只能取上级里的话：收窄之后，把下级里跑出去的话摘掉。
        let keep: HashSet<String> = chosen.into_iter().collect();
        let mut frontier = vec![chapter.to_string()];
        let mut allowed = keep;
        while let Some(up) = frontier.pop() {
            let children: Vec<String> = {
                let mut stmt = tx
                    .prepare("SELECT id FROM chapters WHERE parent = ?1")
                    .map_err(se)?;
                let rows = stmt
                    .query_map(params![up], |r| r.get::<_, String>(0))
                    .map_err(se)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(se)?;
                rows
            };
            for child in children {
                let mut kept_here = HashSet::new();
                for turn in stored_turns(&tx, &child)? {
                    let current = resolver.current(&turn).map(|(id, _, _)| id.clone());
                    match current {
                        Some(id) if allowed.contains(&id) => {
                            kept_here.insert(id);
                        }
                        _ => {
                            tx.execute(
                                "DELETE FROM chapter_turns WHERE chapter = ?1 AND turn = ?2",
                                params![child, turn],
                            )
                            .map_err(se)?;
                        }
                    }
                }
                frontier.push(child);
                allowed = allowed.union(&kept_here).cloned().collect();
            }
        }
        commit_chapters(&tx, &raw.session, captured)?;
        tx.commit().map_err(se)?;
        Ok(())
    }

    /// 保存摘要（用户确认之后）。同时记下此刻的原文指纹。
    pub fn save_chapter_summary(&mut self, chapter: &str, summary: &str) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let raw = raw_chapter(&tx, chapter)?;
        let resolver = Resolver::load(&tx, &raw.session)?;
        let basis = basis_of(&resolver.resolve(&stored_turns(&tx, chapter)?));
        let captured =
            state_journal::capture_row(&tx, &raw.session, T_CHAPTERS, chapter).map_err(se)?;
        tx.execute(
            "UPDATE chapters SET summary = ?2, summary_basis = ?3 WHERE id = ?1",
            params![chapter, summary.trim(), basis],
        )
        .map_err(se)?;
        commit_chapters(&tx, &raw.session, vec![captured])?;
        tx.commit().map_err(se)?;
        Ok(())
    }

    /// 删除一个章节及其全部下级。从它写出的记忆不删，只断开来源。
    pub fn delete_chapter(&mut self, chapter: &str) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let session: Option<String> = tx
            .query_row(
                "SELECT session FROM chapters WHERE id = ?1",
                params![chapter],
                |r| r.get(0),
            )
            .optional()
            .map_err(se)?;
        let captured = match &session {
            Some(s) => capture_chapters(&tx, s)?,
            None => Vec::new(),
        };
        let mut doomed = vec![chapter.to_string()];
        let mut i = 0;
        while i < doomed.len() {
            let mut stmt = tx
                .prepare("SELECT id FROM chapters WHERE parent = ?1")
                .map_err(se)?;
            let children = stmt
                .query_map(params![doomed[i]], |r| r.get::<_, String>(0))
                .map_err(se)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(se)?;
            drop(stmt);
            doomed.extend(children);
            i += 1;
        }
        for id in &doomed {
            tx.execute("DELETE FROM chapter_turns WHERE chapter = ?1", params![id])
                .map_err(se)?;
            tx.execute(
                "DELETE FROM chapter_memories WHERE chapter = ?1",
                params![id],
            )
            .map_err(se)?;
            tx.execute("DELETE FROM chapters WHERE id = ?1", params![id])
                .map_err(se)?;
        }
        if let Some(s) = &session {
            commit_chapters(&tx, s, captured)?;
        }
        tx.commit().map_err(se)?;
        Ok(())
    }

    /// 一个故事的全部章节，按层级树的阅读顺序（章按第一句话排，下级跟在上级后面）。
    pub fn list_chapters(&self, session: &SessionId) -> Result<Vec<Chapter>, StoreError> {
        let conn = self.conn().map_err(se)?;
        let resolver = Resolver::load(&conn, session.as_str())?;
        let raws: Vec<RawChapter> = {
            let mut stmt = conn
                .prepare(
                    "SELECT id, session, level, parent, title, summary, summary_basis, memory_basis \
                     FROM chapters WHERE session = ?1 ORDER BY rowid",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![session.as_str()], |r| {
                    Ok(RawChapter {
                        id: r.get(0)?,
                        session: r.get(1)?,
                        level: r.get(2)?,
                        parent: r.get(3)?,
                        title: r.get(4)?,
                        summary: r.get(5)?,
                        summary_basis: r.get(6)?,
                        memory_basis: r.get(7)?,
                    })
                })
                .map_err(se)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(se)?;
            rows
        };
        let with_memories: HashSet<String> = {
            let mut stmt = conn
                .prepare("SELECT DISTINCT chapter FROM chapter_memories WHERE session = ?1")
                .map_err(se)?;
            let rows = stmt
                .query_map(params![session.as_str()], |r| r.get::<_, String>(0))
                .map_err(se)?
                .collect::<Result<HashSet<_>, _>>()
                .map_err(se)?;
            rows
        };
        let mut built: Vec<Chapter> = Vec::new();
        for raw in raws {
            let lines = resolver.resolve(&stored_turns(&conn, &raw.id)?);
            let basis = basis_of(&lines);
            built.push(Chapter {
                level: ChapterLevel::from_i64(raw.level).unwrap_or(ChapterLevel::Chapter),
                session: SessionId::new(raw.session),
                parent: raw.parent,
                title: raw.title,
                summary: raw.summary,
                first_seq: lines.first().map(|(_, seq, _)| *seq),
                turns: lines
                    .iter()
                    .map(|(id, _, _)| TurnId::new(id.clone()))
                    .collect(),
                summary_stale: !raw.summary_basis.is_empty() && raw.summary_basis != basis,
                memory_stale: !raw.memory_basis.is_empty() && raw.memory_basis != basis,
                has_memories: with_memories.contains(&raw.id),
                id: raw.id,
            });
        }
        //  树序：同一上级下按第一句话排。
        let mut by_parent: HashMap<String, Vec<Chapter>> = HashMap::new();
        for c in built {
            by_parent.entry(c.parent.clone()).or_default().push(c);
        }
        for list in by_parent.values_mut() {
            list.sort_by_key(|c| (c.first_seq.unwrap_or(i64::MAX), c.id.clone()));
        }
        let mut out = Vec::new();
        fn walk(
            parent: &str,
            by_parent: &mut HashMap<String, Vec<Chapter>>,
            out: &mut Vec<Chapter>,
        ) {
            let Some(list) = by_parent.remove(parent) else {
                return;
            };
            for c in list {
                let id = c.id.clone();
                out.push(c);
                walk(&id, by_parent, out);
            }
        }
        walk("", &mut by_parent, &mut out);
        Ok(out)
    }

    /// 一章现在的原文，按故事顺序，带说话人和所在簇。
    pub fn chapter_lines(&self, chapter: &str) -> Result<Vec<ChapterLine>, StoreError> {
        let conn = self.conn().map_err(se)?;
        let raw = raw_chapter(&conn, chapter)?;
        let resolver = Resolver::load(&conn, &raw.session)?;
        let lines = resolver.resolve(&stored_turns(&conn, chapter)?);
        let mut out = Vec::with_capacity(lines.len());
        for (id, seq, body) in lines {
            let (speaker, cluster): (String, String) = conn
                .query_row(
                    "SELECT speaker, cluster_id FROM turns WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(se)?;
            out.push(ChapterLine {
                turn: TurnId::new(id),
                seq,
                speaker: CharacterId::new(speaker),
                body,
                cluster,
            });
        }
        Ok(out)
    }

    /// 簇 id → 当时那处能参与对话的人。
    fn cluster_members(
        conn: &rusqlite::Connection,
        session: &SessionId,
        clusters: &BTreeSet<String>,
    ) -> Result<HashMap<String, Vec<CharacterId>>, StoreError> {
        let events = Self::presence_events(conn, session).map_err(se)?;
        let user = events
            .iter()
            .map(|e| e.character.clone())
            .find(|c| c.is_user());
        let mut out = HashMap::new();
        for cluster in clusters {
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT path, since_seq FROM clusters WHERE id = ?1",
                    params![cluster],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(se)?;
            let Some((path, since)) = row else { continue };
            let (_, active, _) =
                dio_core::cluster::occupancy_at(&events, user.as_ref(), &path, since.max(0) as u64);
            out.insert(cluster.clone(), active);
        }
        Ok(out)
    }

    /// 这一章的出场角色：章内每句话所在簇的在场者，加上说话的人。含用户。
    pub fn chapter_cast(&self, chapter: &str) -> Result<Vec<CharacterId>, StoreError> {
        let lines = self.chapter_lines(chapter)?;
        let conn = self.conn().map_err(se)?;
        let raw = raw_chapter(&conn, chapter)?;
        let session = SessionId::new(raw.session);
        let clusters: BTreeSet<String> = lines
            .iter()
            .map(|l| l.cluster.clone())
            .filter(|c| !c.is_empty())
            .collect();
        let members = Self::cluster_members(&conn, &session, &clusters)?;
        let mut cast: Vec<CharacterId> = Vec::new();
        let mut push = |c: &CharacterId| {
            if !cast.contains(c) {
                cast.push(c.clone());
            }
        };
        for line in &lines {
            push(&line.speaker);
            if let Some(m) = members.get(&line.cluster) {
                for c in m {
                    push(c);
                }
            }
        }
        Ok(cast)
    }

    /// 点一个角色：TA 在这些章节里参与过的话（所在簇里有 TA，或是 TA 说的）。
    ///
    /// `chapters` 为空 = 整个故事里所有被分进章的话都看。返回按故事顺序。
    pub fn character_lines(
        &self,
        session: &SessionId,
        character: &CharacterId,
        chapters: &[String],
    ) -> Result<Vec<ChapterLine>, StoreError> {
        let ids: Vec<String> = if chapters.is_empty() {
            self.list_chapters(session)?
                .into_iter()
                .filter(|c| c.level == ChapterLevel::Chapter)
                .map(|c| c.id)
                .collect()
        } else {
            chapters.to_vec()
        };
        let mut lines: Vec<ChapterLine> = Vec::new();
        let mut seen = HashSet::new();
        for id in &ids {
            for line in self.chapter_lines(id)? {
                if seen.insert(line.turn.as_str().to_string()) {
                    lines.push(line);
                }
            }
        }
        let conn = self.conn().map_err(se)?;
        let clusters: BTreeSet<String> = lines
            .iter()
            .map(|l| l.cluster.clone())
            .filter(|c| !c.is_empty())
            .collect();
        let members = Self::cluster_members(&conn, session, &clusters)?;
        lines.retain(|l| {
            &l.speaker == character
                || members
                    .get(&l.cluster)
                    .is_some_and(|m| m.contains(character))
        });
        lines.sort_by_key(|l| l.seq);
        Ok(lines)
    }

    /// 记下「这条记忆来自这一章」。同一条记忆再记一次覆盖旧的来源。
    pub fn link_chapter_memory(
        &mut self,
        chapter: &str,
        memory: &str,
        character: &CharacterId,
        mode: ChapterMemoryMode,
        include_private: bool,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(se)?;
        let raw = raw_chapter(&conn, chapter)?;
        conn.execute(
            "INSERT INTO chapter_memories (memory, chapter, session, character, mode, \
             include_private, written_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(memory) DO UPDATE SET chapter = excluded.chapter, \
             character = excluded.character, mode = excluded.mode, \
             include_private = excluded.include_private, written_at = excluded.written_at",
            params![
                memory,
                chapter,
                raw.session,
                character.as_str(),
                mode.as_str(),
                i64::from(include_private),
                now_secs()
            ],
        )
        .map_err(se)?;
        Ok(())
    }

    /// 一次写入完成：记下此刻原文的指纹，「原文已改动」据此判断。
    pub fn mark_chapter_memory_written(&mut self, chapter: &str) -> Result<(), StoreError> {
        let mut conn = self.conn().map_err(se)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(se)?;
        let raw = raw_chapter(&tx, chapter)?;
        let resolver = Resolver::load(&tx, &raw.session)?;
        let basis = basis_of(&resolver.resolve(&stored_turns(&tx, chapter)?));
        let captured =
            state_journal::capture_row(&tx, &raw.session, T_CHAPTERS, chapter).map_err(se)?;
        tx.execute(
            "UPDATE chapters SET memory_basis = ?2 WHERE id = ?1",
            params![chapter, basis],
        )
        .map_err(se)?;
        commit_chapters(&tx, &raw.session, vec![captured])?;
        tx.commit().map_err(se)?;
        Ok(())
    }

    /// 来源记录：按章节、角色、方式筛，三者都可不给。
    pub fn chapter_memory_links(
        &self,
        session: &SessionId,
        chapter: Option<&str>,
        character: Option<&CharacterId>,
        mode: Option<ChapterMemoryMode>,
    ) -> Result<Vec<ChapterMemoryLink>, StoreError> {
        let conn = self.conn().map_err(se)?;
        let mut stmt = conn
            .prepare(
                "SELECT memory, chapter, character, mode, include_private FROM chapter_memories \
                 WHERE session = ?1 ORDER BY written_at, memory",
            )
            .map_err(se)?;
        let rows = stmt
            .query_map(params![session.as_str()], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(se)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(se)?;
        Ok(rows
            .into_iter()
            .filter_map(|(memory, ch, who, m, private)| {
                let mode_v = ChapterMemoryMode::parse(&m)?;
                Some(ChapterMemoryLink {
                    memory,
                    chapter: ch,
                    character: CharacterId::new(who),
                    mode: mode_v,
                    include_private: private != 0,
                })
            })
            .filter(|l| chapter.map_or(true, |c| l.chapter == c))
            .filter(|l| character.map_or(true, |c| &l.character == c))
            .filter(|l| mode.map_or(true, |m| l.mode == m))
            .collect())
    }

    /// 世界背景（聊天背景）。没设时为空串。
    pub fn world_background(&self, session: &SessionId) -> Result<String, StoreError> {
        let conn = self.conn().map_err(se)?;
        let found: Option<String> = conn
            .query_row(
                "SELECT background FROM world_settings WHERE session = ?1",
                params![session.as_str()],
                |r| r.get(0),
            )
            .optional()
            .map_err(se)?;
        Ok(found.unwrap_or_default())
    }

    /// 设世界背景；空串 = 清掉。
    pub fn set_world_background(
        &mut self,
        session: &SessionId,
        background: &str,
    ) -> Result<(), StoreError> {
        let conn = self.conn().map_err(se)?;
        conn.execute(
            "INSERT INTO world_settings (session, background) VALUES (?1, ?2) \
             ON CONFLICT(session) DO UPDATE SET background = excluded.background",
            params![session.as_str(), background],
        )
        .map_err(se)?;
        Ok(())
    }
}
