//! 状态流水账（v47）：角色状态、关系、位置的**唯一写入口**。
//!
//! # 为什么要它
//!
//! 删除 / 重生成一条发言时，那条发言带来的状态变化也该撤回（见
//! `docs/design/STATE_OWNERSHIP_CONTRACT.md` §五）。旧做法是每条新发言落库时
//! 拍一张整场快照（`state_snapshots`），只在删除连续到末尾时整表覆盖回去。
//! 流水账换成按字段记账：谁、因为哪几条发言、把哪个字段从什么改成了什么。
//!
//! # 一行流水
//!
//! `state_journal(id, session, actor, table_name, row_key, field,
//! before_json, after_json, created_at, retracted_at)`，来源发言另存在
//! `state_journal_sources(journal_id, turn)`：一次写入可以有多条来源（StateLLM
//! 读的是一段证据窗口），一张链接表比一列 JSON 好查（按发言找流水要走索引）。
//!
//! 与契约文字的两处出入（已写回契约）：
//!
//! * 列名是 `before_json` / `after_json`：`before` / `after` 在 SQLite 里是
//!   关键字，裸写容易在某条语句里忘了加引号；
//! * `source_turn` 不是一列，是上面那张链接表。
//!
//! # 记哪些字段
//!
//! * `character_states`，`row_key` = 角色 id：`health`、`position`（界/域/场/处
//!   四列一起记，一次移动是一件事）、`emotional_state`、四个 `evolved_*`、
//!   `companion`（追随 / 寄宿 / 现身与两个开关五列一起记）。冷启动计数与会话
//!   卡实例不记：前者是运行时计数，后者归卡片修订（不在第一期）。
//! * `character_relationships`，`row_key` = `owner/target`，字段 `summary`；
//!   `null` = 没有这一行（新建记 `before = null`，删除记 `after = null`）。
//!
//! `character_states` 一行不会因为撤回被删掉：它同时是「这个人在不在这个世界」
//! 的名册行，还挂着冷启动等别的列。某个字段重算成 `null`（这一行在第一条流水
//! 之前还不存在）时，只把这个字段写回列默认值。
//!
//! # 追随者的位置不记账
//!
//! 追随者 / 寄宿者的位置由玩家推导（`dio_app::companion::reconcile`），走
//! [`write_derived_position`]，不写流水。玩家位置被撤回后由调用方重新对齐。
//!
//! # 写入
//!
//! 每个写入函数在同一个事务里：读旧值 → 执行原来的那条 SQL → 读新值 → 对每个
//! 变了的字段追加一行流水并挂上来源。没变的字段不记（每轮开头的绑定会把位置
//! 原样再写一遍，那不是一次变化）。
//!
//! # 撤回
//!
//! [`retract`]：来源落在给定发言里的流水全部标 `retracted_at`，受影响的每个
//! `(table, row_key, field)` 按剩余流水重算：最后一条未撤回的 `after`；全部
//! 撤回则取最早一条的 `before`。与删除顺序无关，中间删、跳着删都一样。
//! [`unretract`] 反过来清掉 `retracted_at` 再同样重算。

use rusqlite::types::Value;
use rusqlite::{params, OptionalExtension, Transaction};

use super::journal_world::{self, LORE_KEY, T_LORE};
use serde_json::{Map, Value as Json};

/// 谁写的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateActor {
    /// 角色自改（【记】、自身状态标记、角色自己的工具）。
    SelfWrite,
    /// 提议获批。
    Approved,
    /// 状态模型结算。
    StateLlm,
    /// 后台任务。
    Bg,
    /// 主人手改（设置页、斜杠命令）。没有来源发言，删除对话永远不撤它。
    User,
    /// 引擎自己的种子写入（开场位置、绑定时的基线、加入名册）。没有来源发言。
    ///
    /// 契约 §5.2 列了五种；这一种是实现时补的：把「开场时站在哪」记成主人
    /// 手改不对，记成角色自改更不对。它和 `user` 一样不会被删除撤回。
    System,
}

impl StateActor {
    /// 存进 `actor` 列的写法。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SelfWrite => "self",
            Self::Approved => "approved",
            Self::StateLlm => "state_llm",
            Self::Bg => "bg",
            Self::User => "user",
            Self::System => "system",
        }
    }
}

/// 一次写入的出处：谁写的、因为哪几条发言。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateSource {
    /// 谁写的。
    pub actor: StateActor,
    /// 由哪几条发言产生。主人手改与种子写入为空。
    pub turns: Vec<String>,
}

impl StateSource {
    /// 任意出处。空串的发言 id 会被丢掉。
    pub fn new<I, S>(actor: StateActor, turns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut out: Vec<String> = Vec::new();
        for t in turns {
            let t: String = t.into();
            if !t.trim().is_empty() && !out.contains(&t) {
                out.push(t);
            }
        }
        Self { actor, turns: out }
    }

    /// 主人手改：没有来源发言。
    pub fn user() -> Self {
        Self {
            actor: StateActor::User,
            turns: Vec::new(),
        }
    }

    /// 引擎种子写入：没有来源发言。
    pub fn system() -> Self {
        Self {
            actor: StateActor::System,
            turns: Vec::new(),
        }
    }
}

/// 删除时撤回哪些字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetractPolicy {
    /// 位置是否一并撤回（设置「位置也一并撤回」）。
    pub include_positions: bool,
}

impl Default for RetractPolicy {
    fn default() -> Self {
        Self {
            include_positions: true,
        }
    }
}

/// 一次撤回（或恢复）的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RetractReport {
    /// 这组发言名下有没有流水（不论这次撤没撤）。没有 = 流水上线前的旧发言，
    /// 或者这几条发言本来就没改过状态。
    pub journaled: bool,
    /// 这次标了（或清掉了）`retracted_at` 的流水条数。
    pub rows: usize,
    /// 重算后值真的变了的字段数。
    pub changed_fields: usize,
    /// 位置被重算过的角色（调用方据此重新对齐追随者）。
    pub moved: Vec<String>,
    /// 健康或位置变了的角色（已各追加一行状态历史）。
    pub restated: Vec<String>,
    /// 重算后变了的记忆条数（v48）。
    pub memories: usize,
    /// 会话卡实例或卡片修订链变了的角色（v48）。调用方据此把卡重新读进 kernel。
    pub cards: Vec<String>,
    /// 重算后变了的世界数据（v49：结算点、时钟、幕、地图、待审提议、章节、设定集），
    /// 每张表一项，按表名去重。调用方据此决定要不要刷新地图、提议列表等。
    pub world: Vec<String>,
}

pub(super) const T_STATES: &str = "character_states";
pub(super) const T_RELS: &str = "character_relationships";
/// 记忆（v48）：`row_key` = 记忆 id，字段 [`ROW_FIELD`]，值 = `{head, status}`；
/// `null` = 这一条还不存在（撤回到这里 = 软删）。
pub(super) const T_MEMORIES: &str = "memories";
/// 卡片修订链（v48）：`row_key` = 角色 id，字段 [`ROW_FIELD`]，值 = 版本号。
/// 链与世界无关，流水的 `session` 取来源发言所在的那一场，没有来源时为空串。
pub(super) const T_CARD_REVS: &str = "card_revisions";
/// 按行存放的数据以一次写入为单位记账：整行一个字段。
pub(super) const ROW_FIELD: &str = "*";

/// `character_states` 里记账的字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StateField {
    Health,
    Position,
    Emotional,
    Personality,
    Principles,
    Goals,
    Anchors,
    Companion,
    /// 会话卡实例（v48）：`instance_card_json` 与 `instance_base_version` 一起记，
    /// 一次保存是一件事。长期评估落到这里，来源是被采纳候选引用的发言。
    CardInstance,
}

pub(super) const ALL_STATE_FIELDS: [StateField; 9] = [
    StateField::Health,
    StateField::Position,
    StateField::Emotional,
    StateField::Personality,
    StateField::Principles,
    StateField::Goals,
    StateField::Anchors,
    StateField::Companion,
    StateField::CardInstance,
];

impl StateField {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Health => "health",
            Self::Position => "position",
            Self::Emotional => "emotional_state",
            Self::Personality => "evolved_personality",
            Self::Principles => "evolved_principles",
            Self::Goals => "evolved_long_term_goals",
            Self::Anchors => "evolved_role_anchors",
            Self::Companion => "companion",
            Self::CardInstance => "card_instance",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        ALL_STATE_FIELDS.iter().copied().find(|f| f.key() == key)
    }

    /// 这个字段占的列，以及每列的默认值（字段重算成 `null` 时写回它）。
    fn columns(self) -> &'static [(&'static str, Default_)] {
        use Default_::{Int, Null, Text};
        match self {
            Self::Health => &[("health", Text("Normal"))],
            Self::Position => &[
                ("realm", Text("")),
                ("zone", Text("")),
                ("scene", Text("")),
                ("detail", Text("")),
            ],
            Self::Emotional => &[("emotional_state", Text(""))],
            Self::Personality => &[("evolved_personality", Text(""))],
            Self::Principles => &[("evolved_principles", Text(""))],
            Self::Goals => &[("evolved_long_term_goals", Text(""))],
            Self::Anchors => &[("evolved_role_anchors", Text(""))],
            Self::Companion => &[
                ("follow_target", Text("")),
                ("reside_host", Text("")),
                ("manifested", Int(0)),
                ("may_leave", Int(0)),
                ("may_manifest", Int(0)),
            ],
            Self::CardInstance => &[
                ("instance_card_json", Null),
                ("instance_base_version", Null),
            ],
        }
    }

    /// 单列字段存成一个 JSON 值，多列字段存成按列名的对象。
    fn multi(self) -> bool {
        self.columns().len() > 1
    }
}

#[derive(Debug, Clone, Copy)]
enum Default_ {
    Text(&'static str),
    Int(i64),
    Null,
}

impl Default_ {
    fn value(self) -> Value {
        match self {
            Self::Text(s) => Value::Text(s.to_string()),
            Self::Int(i) => Value::Integer(i),
            Self::Null => Value::Null,
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn to_json(v: Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Integer(i) => Json::from(i),
        Value::Real(f) => serde_json::Number::from_f64(f)
            .map(Json::Number)
            .unwrap_or(Json::Null),
        Value::Text(s) => Json::String(s),
        Value::Blob(b) => Json::String(String::from_utf8_lossy(&b).into_owned()),
    }
}

fn from_json(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Integer(i64::from(*b)),
        Json::Number(n) => n
            .as_i64()
            .map(Value::Integer)
            .or_else(|| n.as_f64().map(Value::Real))
            .unwrap_or(Value::Null),
        Json::String(s) => Value::Text(s.clone()),
        other => Value::Text(other.to_string()),
    }
}

/// 关系的 `row_key`。角色 id 里没有 `/`。
pub(super) fn rel_key(owner: &str, target: &str) -> String {
    format!("{owner}/{target}")
}

fn split_rel_key(key: &str) -> Option<(&str, &str)> {
    key.split_once('/')
}

/// 读一个 `character_states` 字段的当前值；这一行不存在时为 `None`。
pub(super) fn read_state_field(
    tx: &Transaction<'_>,
    session: &str,
    character: &str,
    field: StateField,
) -> rusqlite::Result<Option<Json>> {
    let cols = field.columns();
    let names = cols.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(", ");
    let row: Option<Vec<Value>> = tx
        .query_row(
            &format!("SELECT {names} FROM character_states WHERE session = ?1 AND character = ?2"),
            params![session, character],
            |r| {
                let mut out = Vec::with_capacity(cols.len());
                for i in 0..cols.len() {
                    out.push(r.get::<_, Value>(i)?);
                }
                Ok(out)
            },
        )
        .optional()?;
    Ok(row.map(|values| {
        if field.multi() {
            let mut obj = Map::new();
            for ((name, _), v) in cols.iter().zip(values) {
                obj.insert((*name).to_string(), to_json(v));
            }
            Json::Object(obj)
        } else {
            to_json(values.into_iter().next().unwrap_or(Value::Null))
        }
    }))
}

/// 读一条关系的当前值；没有这一行时为 `None`。
pub(super) fn read_relationship(
    tx: &Transaction<'_>,
    session: &str,
    owner: &str,
    target: &str,
) -> rusqlite::Result<Option<Json>> {
    let row: Option<String> = tx
        .query_row(
            "SELECT summary FROM character_relationships \
             WHERE session = ?1 AND owner = ?2 AND target = ?3",
            params![session, owner, target],
            |r| r.get(0),
        )
        .optional()?;
    Ok(row.map(Json::String))
}

/// 一个字段在写入前的样子，写完之后拿来比。
pub(super) struct Captured {
    table: &'static str,
    row_key: String,
    field: &'static str,
    state_field: Option<StateField>,
    before: Option<Json>,
}

/// 写入前读下一个 `character_states` 角色的这些字段。
pub(super) fn capture_state(
    tx: &Transaction<'_>,
    session: &str,
    character: &str,
    fields: &[StateField],
) -> rusqlite::Result<Vec<Captured>> {
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        out.push(Captured {
            table: T_STATES,
            row_key: character.to_string(),
            field: f.key(),
            state_field: Some(*f),
            before: read_state_field(tx, session, character, *f)?,
        });
    }
    Ok(out)
}

/// 写入前读下一条关系。
pub(super) fn capture_relationship(
    tx: &Transaction<'_>,
    session: &str,
    owner: &str,
    target: &str,
) -> rusqlite::Result<Captured> {
    Ok(Captured {
        table: T_RELS,
        row_key: rel_key(owner, target),
        field: "summary",
        state_field: None,
        before: read_relationship(tx, session, owner, target)?,
    })
}

/// 写入前读下一行世界数据（v49，见 `journal_world`）。世界时钟记字段
/// `in_story_time`，其余按行记 [`ROW_FIELD`]。
pub(super) fn capture_row(
    tx: &Transaction<'_>,
    session: &str,
    table: &'static str,
    row_key: &str,
) -> rusqlite::Result<Captured> {
    Ok(Captured {
        table,
        row_key: row_key.to_string(),
        field: row_field_of(table),
        state_field: None,
        before: journal_world::read_row(tx, session, table, row_key)?,
    })
}

/// 刚插入的一行（自增 id 写完才知道）：写入前不存在。
pub(super) fn created_row(table: &'static str, row_key: &str) -> Captured {
    Captured {
        table,
        row_key: row_key.to_string(),
        field: row_field_of(table),
        state_field: None,
        before: None,
    }
}

fn row_field_of(table: &str) -> &'static str {
    if table == journal_world::T_CLOCK {
        journal_world::CLOCK_FIELD
    } else {
        ROW_FIELD
    }
}

fn current_of(tx: &Transaction<'_>, session: &str, c: &Captured) -> rusqlite::Result<Option<Json>> {
    if journal_world::is_world_table(c.table) {
        return journal_world::read_row(tx, session, c.table, &c.row_key);
    }
    match c.state_field {
        Some(f) => read_state_field(tx, session, &c.row_key, f),
        None => match split_rel_key(&c.row_key) {
            Some((o, t)) => read_relationship(tx, session, o, t),
            None => Ok(None),
        },
    }
}

/// 写入之后：每个变了的字段追加一行流水并挂上来源。返回追加的条数。
pub(super) fn commit(
    tx: &Transaction<'_>,
    session: &str,
    captured: Vec<Captured>,
    source: &StateSource,
) -> rusqlite::Result<usize> {
    let mut n = 0;
    for c in captured {
        let after = current_of(tx, session, &c)?;
        if after == c.before {
            continue;
        }
        append(
            tx,
            session,
            c.table,
            &c.row_key,
            c.field,
            c.before.as_ref(),
            after.as_ref(),
            source,
        )?;
        n += 1;
    }
    Ok(n)
}

/// 写闸（第三期）拒绝一次写入时错误信息里带的固定字样。
///
/// 被拒的写入整个事务回滚：数据行与流水都不落。错误穿过各写入方自己的错误类型
/// （`StoreError`、`MemoryError`）时只剩文字，所以调用方按这段字样认它，见
/// [`is_write_refused`]。
pub const WRITE_REFUSED: &str = "write refused: a source turn was deleted";

/// 写闸拒绝的写入：来源发言里有已删除的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRefused {
    /// 已删除的那几条来源发言。
    pub turns: Vec<String>,
}

impl std::fmt::Display for WriteRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{WRITE_REFUSED} ({})", self.turns.join(", "))
    }
}

impl std::error::Error for WriteRefused {}

/// 一条错误信息是不是写闸拒绝（来源发言已删除，这次写入整个没落）。
///
/// 调用方据此把后台结果当作「已作废」：记一笔日志、任务标作废、不重试。
pub fn is_write_refused(message: &str) -> bool {
    message.contains(WRITE_REFUSED)
}

/// 标记「这句话没了」的 `superseded_by` 字面值（与 `dio_app::chat` 的
/// `DELETED_MARKER` / `REGENERATED_MARKER` / `RETRACTED_MARKER` 一致）。
const REMOVAL_MARKERS: [&str; 3] = ["deleted", "regenerated", "retracted"];

/// 这些发言里已经删掉的（第三期写闸）。
///
/// 一条发言沿 `superseded_by` 往后找：走到当前行（空串）= 还在；走到删除 /
/// 重生成 / 随整轮撤回的标记，或指向一行库里没有的发言 = 删了。手改留下的旧版本
/// 指向新版本，新版本还在就算还在：那句话仍然说着，只是换了字。`turns` 里根本
/// 没有的 id（章节键、幂等键、测试里的假 id）不算发言，不拦。
pub(super) fn dead_turns(tx: &Transaction<'_>, turns: &[String]) -> rusqlite::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut stmt = tx.prepare("SELECT superseded_by FROM turns WHERE id = ?1")?;
    for turn in turns {
        let mut at = turn.clone();
        let mut dead = false;
        for hop in 0..64 {
            let next: Option<String> = stmt.query_row(params![at], |r| r.get(0)).optional()?;
            match next {
                None => {
                    dead = hop > 0;
                    break;
                }
                Some(s) if s.is_empty() => break,
                Some(s) if REMOVAL_MARKERS.contains(&s.as_str()) => {
                    dead = true;
                    break;
                }
                Some(s) => at = s,
            }
        }
        if dead && !out.contains(turn) {
            out.push(turn.clone());
        }
    }
    Ok(out)
}

/// ⭐ 写闸（第三期）：来源发言里只要有一条已删除，整次写入拒绝。
///
/// 在每一次记账（[`append`]）里、与数据写入同一个事务里问：后台任务查过「没被
/// 作废」之后、真正落地之前发言被删的那段空档，以及从来不查的写入方，都在这里
/// 拦下。拒绝 = 返回带 [`WriteRefused`] 的错误，调用方的 `?` 让事务回滚，数据行
/// 与流水一起不落。没有来源的写入（主人手改、种子）不受影响。
fn gate(tx: &Transaction<'_>, source: &StateSource) -> rusqlite::Result<()> {
    if source.turns.is_empty() {
        return Ok(());
    }
    let dead = dead_turns(tx, &source.turns)?;
    if dead.is_empty() {
        return Ok(());
    }
    Err(rusqlite::Error::ToSqlConversionFailure(Box::new(
        WriteRefused { turns: dead },
    )))
}

#[allow(clippy::too_many_arguments)]
fn append(
    tx: &Transaction<'_>,
    session: &str,
    table: &str,
    row_key: &str,
    field: &str,
    before: Option<&Json>,
    after: Option<&Json>,
    source: &StateSource,
) -> rusqlite::Result<i64> {
    gate(tx, source)?;
    tx.execute(
        "INSERT INTO state_journal \
         (session, actor, table_name, row_key, field, before_json, after_json, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            session,
            source.actor.as_str(),
            table,
            row_key,
            field,
            before.map(Json::to_string),
            after.map(Json::to_string),
            now_ms(),
        ],
    )?;
    let id = tx.last_insert_rowid();
    for turn in &source.turns {
        tx.execute(
            "INSERT OR IGNORE INTO state_journal_sources (journal_id, turn) VALUES (?1, ?2)",
            params![id, turn],
        )?;
    }
    Ok(id)
}

/// 一次按行写入的流水（v48）：记忆、卡片修订。整行一个字段 [`ROW_FIELD`]，
/// 一次写入一行流水 —— 撤回以一次写入为单位（契约 §5.3 第 3 点）。
#[allow(clippy::too_many_arguments)]
pub(super) fn append_row(
    tx: &Transaction<'_>,
    session: &str,
    table: &str,
    row_key: &str,
    before: Option<&Json>,
    after: Option<&Json>,
    source: &StateSource,
) -> rusqlite::Result<i64> {
    append(
        tx, session, table, row_key, ROW_FIELD, before, after, source,
    )
}

/// 候选来源里真实存在的发言（v48），按给出的顺序、去重。
///
/// 记忆与卡片的写入方手里的「来源」不全是发言 id：【记】与界面手写用的是幂等键，
/// 章节统一写入用的是章节键。只有 `turns` 里真有的那几条算来源；一条都没有 =
/// 没有来源（主人手写、种子），删除对话不撤它。`session` 为 `None` 时不限场次。
pub(super) fn existing_turns(
    tx: &Transaction<'_>,
    session: Option<&str>,
    candidates: &[String],
) -> rusqlite::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut stmt = tx.prepare("SELECT session FROM turns WHERE id = ?1")?;
    for c in candidates {
        if c.trim().is_empty() || out.contains(c) {
            continue;
        }
        let found: Option<String> = stmt.query_row(params![c], |r| r.get(0)).optional()?;
        match (found, session) {
            (Some(s), Some(want)) if s == want => out.push(c.clone()),
            (Some(_), None) => out.push(c.clone()),
            _ => {}
        }
    }
    Ok(out)
}

/// 一条发言在哪一场（卡片修订链不分场次，流水的 `session` 取第一条来源的场次）。
pub(super) fn session_of_turn(
    tx: &Transaction<'_>,
    turn: &str,
) -> rusqlite::Result<Option<String>> {
    tx.query_row(
        "SELECT session FROM turns WHERE id = ?1",
        params![turn],
        |r| r.get(0),
    )
    .optional()
}

/// 一条记忆名下流水里出现过的修订：仍有未撤回流水指着的（`live`），以及只被
/// 已撤回流水指着的（`dead`）。重算记忆时据此把修订的有效编号收起或放回。
pub(super) fn memory_heads(
    tx: &Transaction<'_>,
    session: &str,
    memory: &str,
) -> rusqlite::Result<(Vec<String>, Vec<String>)> {
    let mut stmt = tx.prepare(
        "SELECT after_json, retracted_at IS NOT NULL FROM state_journal \
         WHERE session = ?1 AND table_name = ?2 AND row_key = ?3 ORDER BY id",
    )?;
    let rows = stmt
        .query_map(params![session, T_MEMORIES, memory], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, bool>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut live: Vec<String> = Vec::new();
    let mut dead: Vec<String> = Vec::new();
    for (after, retracted) in rows {
        let head = after
            .and_then(|a| serde_json::from_str::<Json>(&a).ok())
            .and_then(|v| v.get("head").and_then(Json::as_str).map(str::to_string));
        let Some(head) = head else { continue };
        let bucket = if retracted { &mut dead } else { &mut live };
        if !bucket.contains(&head) {
            bucket.push(head);
        }
    }
    dead.retain(|h| !live.contains(h));
    Ok((live, dead))
}

/// 卡片修订链按流水重新标记藏起的版本（v48）：一个版本只被已撤回的流水写出、
/// 没有未撤回的流水写出它时藏起（`retracted_at` 非空），否则露出。返回状态变了的
/// 版本数。链的头是露出的最大版本号，等于「最后一条未撤回流水的 `after`」：
/// 版本号随写入单调增长。
fn sync_card_versions(tx: &Transaction<'_>, character: &str) -> rusqlite::Result<usize> {
    let rows: Vec<(Option<String>, bool)> = {
        let mut stmt = tx.prepare(
            "SELECT after_json, retracted_at IS NOT NULL FROM state_journal \
             WHERE table_name = ?1 AND row_key = ?2 ORDER BY id",
        )?;
        let it = stmt.query_map(params![T_CARD_REVS, character], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        it.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut live: Vec<i64> = Vec::new();
    let mut dead: Vec<i64> = Vec::new();
    for (after, retracted) in rows {
        let Some(v) = after
            .and_then(|a| serde_json::from_str::<Json>(&a).ok())
            .and_then(|v| v.as_i64())
        else {
            continue;
        };
        if retracted {
            dead.push(v);
        } else {
            live.push(v);
        }
    }
    let now = now_ms();
    let mut n = 0;
    for v in &dead {
        if live.contains(v) {
            continue;
        }
        n += tx.execute(
            "UPDATE card_revisions SET retracted_at = ?3 \
             WHERE character = ?1 AND version = ?2 AND retracted_at IS NULL",
            params![character, v, now],
        )?;
    }
    for v in &live {
        n += tx.execute(
            "UPDATE card_revisions SET retracted_at = NULL \
             WHERE character = ?1 AND version = ?2 AND retracted_at IS NOT NULL",
            params![character, v],
        )?;
    }
    Ok(n)
}

/// 设定集版本链按流水重新标记藏起的版本（v49），与 [`sync_card_versions`] 同一个
/// 做法：一个版本只被已撤回的流水写出时藏起，否则露出。头 = 露出的最大版本号。
fn sync_lore_versions(tx: &Transaction<'_>, session: &str) -> rusqlite::Result<usize> {
    let rows: Vec<(Option<String>, bool)> = {
        let mut stmt = tx.prepare(
            "SELECT after_json, retracted_at IS NOT NULL FROM state_journal \
             WHERE session = ?1 AND table_name = ?2 AND row_key = ?3 ORDER BY id",
        )?;
        let it = stmt.query_map(params![session, T_LORE, LORE_KEY], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        it.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut live: Vec<i64> = Vec::new();
    let mut dead: Vec<i64> = Vec::new();
    for (after, retracted) in rows {
        let Some(v) = after
            .and_then(|a| serde_json::from_str::<Json>(&a).ok())
            .and_then(|v| v.as_i64())
        else {
            continue;
        };
        if retracted {
            dead.push(v);
        } else {
            live.push(v);
        }
    }
    let now = now_ms();
    let mut n = 0;
    for v in &dead {
        if live.contains(v) {
            continue;
        }
        n += tx.execute(
            "UPDATE lore_revisions SET retracted_at = ?3 \
             WHERE session = ?1 AND version = ?2 AND retracted_at IS NULL",
            params![session, v, now],
        )?;
    }
    for v in &live {
        n += tx.execute(
            "UPDATE lore_revisions SET retracted_at = NULL \
             WHERE session = ?1 AND version = ?2 AND retracted_at IS NOT NULL",
            params![session, v],
        )?;
    }
    Ok(n)
}

/// 把一个字段写成给定的值（`None` = 列默认值 / 删掉关系行）。
fn apply_value(
    tx: &Transaction<'_>,
    session: &str,
    table: &str,
    row_key: &str,
    field: &str,
    value: Option<&Json>,
) -> rusqlite::Result<()> {
    if table == T_MEMORIES {
        return super::repo::apply_memory_value(tx, session, row_key, value);
    }
    if table == T_CARD_REVS || table == T_LORE {
        //  卡片修订 / 设定集版本不按值写回，按流水重新标记藏起的版本（见 `recompute_keys`）。
        return Ok(());
    }
    if journal_world::is_world_table(table) {
        return journal_world::write_row(tx, session, table, row_key, value);
    }
    let now = now_ms().to_string();
    if table == T_RELS {
        let Some((owner, target)) = split_rel_key(row_key) else {
            return Ok(());
        };
        match value.and_then(Json::as_str) {
            Some(summary) => {
                tx.execute(
                    "INSERT INTO character_relationships (session, owner, target, summary, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(session, owner, target) DO UPDATE SET \
                       summary = excluded.summary, updated_at = excluded.updated_at",
                    params![session, owner, target, summary, now],
                )?;
            }
            None => {
                tx.execute(
                    "DELETE FROM character_relationships \
                     WHERE session = ?1 AND owner = ?2 AND target = ?3",
                    params![session, owner, target],
                )?;
            }
        }
        return Ok(());
    }
    let Some(sf) = StateField::from_key(field) else {
        return Ok(());
    };
    let cols = sf.columns();
    let values: Vec<Value> = cols
        .iter()
        .map(|(name, default)| {
            let picked = match value {
                None => None,
                Some(v) if sf.multi() => v.get(*name).filter(|x| !x.is_null()).map(from_json),
                Some(v) => (!v.is_null()).then(|| from_json(v)),
            };
            picked.unwrap_or_else(|| default.value())
        })
        .collect();
    let exists: bool = tx
        .query_row(
            "SELECT COUNT(*) FROM character_states WHERE session = ?1 AND character = ?2",
            params![session, row_key],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)?;
    if !exists && value.is_none() {
        // 这一行在第一条流水之前就不存在，现在也不存在：没有要写回的东西。
        return Ok(());
    }
    let names: Vec<&str> = cols.iter().map(|(c, _)| *c).collect();
    let marks = (0..names.len())
        .map(|i| format!("?{}", i + 4))
        .collect::<Vec<_>>()
        .join(", ");
    let updates = names
        .iter()
        .map(|c| format!("{c} = excluded.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT INTO character_states (session, character, updated_at, {}) \
         VALUES (?1, ?2, ?3, {marks}) \
         ON CONFLICT(session, character) DO UPDATE SET {updates}, updated_at = excluded.updated_at",
        names.join(", ")
    );
    let mut all: Vec<Value> = vec![
        Value::Text(session.to_string()),
        Value::Text(row_key.to_string()),
        Value::Text(now),
    ];
    all.extend(values);
    tx.execute(&sql, rusqlite::params_from_iter(all))?;
    Ok(())
}

/// 不写流水的位置写入：追随者 / 寄宿者跟着玩家走（位置由玩家推导）。
pub(super) fn write_derived_position(
    tx: &Transaction<'_>,
    session: &str,
    character: &str,
    position: &dio_core::session::position::CharacterPosition,
) -> rusqlite::Result<()> {
    let mut obj = Map::new();
    obj.insert("realm".into(), Json::String(position.realm.to_string()));
    obj.insert("zone".into(), Json::String(position.zone.to_string()));
    obj.insert("scene".into(), Json::String(position.scene.to_string()));
    obj.insert(
        "detail".into(),
        Json::String(
            position
                .detail
                .as_ref()
                .map(|d| d.to_string())
                .unwrap_or_default(),
        ),
    );
    apply_value(
        tx,
        session,
        T_STATES,
        character,
        "position",
        Some(&Json::Object(obj)),
    )
}

type Key = (String, String, String);

/// 某组发言名下（未撤回 / 已撤回）的流水 id 与它们的键。
fn rows_for_turns(
    tx: &Transaction<'_>,
    session: &str,
    turns: &[String],
    retracted: bool,
    policy: RetractPolicy,
) -> rusqlite::Result<(bool, Vec<(i64, Key)>)> {
    let mut journaled = false;
    let mut out: Vec<(i64, Key)> = Vec::new();
    let mut stmt = tx.prepare(
        "SELECT j.id, j.table_name, j.row_key, j.field, j.retracted_at IS NOT NULL \
         FROM state_journal j JOIN state_journal_sources s ON s.journal_id = j.id \
         WHERE j.session = ?1 AND s.turn = ?2 ORDER BY j.id",
    )?;
    for turn in turns {
        let rows = stmt.query_map(params![session, turn], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (id, table, key, field, is_retracted) = row?;
            journaled = true;
            if is_retracted != retracted {
                continue;
            }
            if !policy.include_positions && table == T_STATES && field == "position" {
                continue;
            }
            if out.iter().any(|(i, _)| *i == id) {
                continue;
            }
            out.push((id, (table, key, field)));
        }
    }
    Ok((journaled, out))
}

/// 按剩余流水算一个键现在该是什么：最后一条未撤回的 `after`；全部撤回则取
/// 最早一条的 `before`。没有流水时返回 `None`（不该发生：调用方只对有流水的键问）。
fn recompute_value(
    tx: &Transaction<'_>,
    session: &str,
    key: &Key,
) -> rusqlite::Result<Option<Option<Json>>> {
    let parse =
        |s: Option<String>| -> Option<Json> { s.and_then(|s| serde_json::from_str(&s).ok()) };
    let live: Option<Option<String>> = tx
        .query_row(
            "SELECT after_json FROM state_journal \
             WHERE session = ?1 AND table_name = ?2 AND row_key = ?3 AND field = ?4 \
               AND retracted_at IS NULL ORDER BY id DESC LIMIT 1",
            params![session, key.0, key.1, key.2],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(after) = live {
        return Ok(Some(parse(after)));
    }
    let first: Option<Option<String>> = tx
        .query_row(
            "SELECT before_json FROM state_journal \
             WHERE session = ?1 AND table_name = ?2 AND row_key = ?3 AND field = ?4 \
             ORDER BY id ASC LIMIT 1",
            params![session, key.0, key.1, key.2],
            |r| r.get(0),
        )
        .optional()?;
    Ok(first.map(parse))
}

fn current_value(tx: &Transaction<'_>, session: &str, key: &Key) -> rusqlite::Result<Option<Json>> {
    if journal_world::is_world_table(&key.0) {
        return journal_world::read_row(tx, session, &key.0, &key.1);
    }
    if key.0 == T_MEMORIES {
        return super::repo::read_memory_value(tx, &key.1);
    }
    if key.0 == T_RELS {
        return match split_rel_key(&key.1) {
            Some((o, t)) => read_relationship(tx, session, o, t),
            None => Ok(None),
        };
    }
    match StateField::from_key(&key.2) {
        Some(f) => read_state_field(tx, session, &key.1, f),
        None => Ok(None),
    }
}

/// 值是否「等于」：`None` 与全默认值的那一行在读回时不同，但写回默认值之后
/// 再读，读到的就是默认值 —— 这里按写回之后会读到的样子比。
fn same(
    tx: &Transaction<'_>,
    session: &str,
    key: &Key,
    want: &Option<Json>,
) -> rusqlite::Result<bool> {
    let now = current_value(tx, session, key)?;
    if key.0 == T_MEMORIES {
        //  「这一条不存在」写回来是软删：按状态比，不比修订。
        let status = |v: &Option<Json>| {
            v.as_ref()
                .and_then(|v| v.get("status"))
                .and_then(Json::as_str)
                .map(str::to_string)
        };
        return Ok(match want {
            None => now.is_none() || status(&now).as_deref() == Some("SoftDeleted"),
            Some(_) => &now == want,
        });
    }
    if &now == want {
        return Ok(true);
    }
    if want.is_none() && key.0 == T_STATES {
        if let (Some(f), Some(now)) = (StateField::from_key(&key.2), now.as_ref()) {
            let defaults: Vec<Json> = f
                .columns()
                .iter()
                .map(|(_, d)| to_json(d.value()))
                .collect();
            let as_default = if f.multi() {
                let mut obj = Map::new();
                for ((name, _), d) in f.columns().iter().zip(defaults) {
                    obj.insert((*name).to_string(), d);
                }
                Json::Object(obj)
            } else {
                defaults.into_iter().next().unwrap_or(Json::Null)
            };
            return Ok(*now == as_default);
        }
    }
    Ok(false)
}

fn recompute_keys(
    tx: &Transaction<'_>,
    session: &str,
    keys: &[Key],
    reason: &str,
    report: &mut RetractReport,
) -> rusqlite::Result<()> {
    let mut restated: Vec<String> = Vec::new();
    for key in keys {
        if key.0 == T_CARD_REVS {
            if sync_card_versions(tx, &key.1)? > 0 {
                report.changed_fields += 1;
                if !report.cards.contains(&key.1) {
                    report.cards.push(key.1.clone());
                }
            }
            continue;
        }
        if key.0 == T_LORE {
            if sync_lore_versions(tx, session)? > 0 {
                report.changed_fields += 1;
                if !report.world.contains(&key.0) {
                    report.world.push(key.0.clone());
                }
            }
            continue;
        }
        let Some(want) = recompute_value(tx, session, key)? else {
            continue;
        };
        if same(tx, session, key, &want)? {
            if key.0 == T_MEMORIES {
                //  值没变（之后的写入挡住了），但只被撤回流水写出的那一版修订
                //  仍要收起有效编号：界面按有效修订列历史。
                apply_value(tx, session, &key.0, &key.1, &key.2, want.as_ref())?;
            }
            continue;
        }
        apply_value(tx, session, &key.0, &key.1, &key.2, want.as_ref())?;
        report.changed_fields += 1;
        if key.0 == T_MEMORIES {
            report.memories += 1;
        }
        if journal_world::is_world_table(&key.0) && !report.world.contains(&key.0) {
            report.world.push(key.0.clone());
        }
        if key.0 == T_STATES && key.2 == "card_instance" && !report.cards.contains(&key.1) {
            report.cards.push(key.1.clone());
        }
        if key.0 == T_STATES && key.2 == "position" && !report.moved.contains(&key.1) {
            report.moved.push(key.1.clone());
        }
        if key.0 == T_STATES
            && (key.2 == "position" || key.2 == "health")
            && !restated.contains(&key.1)
        {
            restated.push(key.1.clone());
        }
    }
    // 状态历史只追加：记下这次重算，让「为什么位置变了」查得到，也让按「最新一行
    // 历史」去重的写入方读到撤回之后的值。`at_seq` 落在剩下的最后一条发言之后。
    if !restated.is_empty() {
        let at_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM turns WHERE session = ?1 AND superseded_by = ''",
            params![session],
            |r| r.get(0),
        )?;
        let now = now_ms().to_string();
        for character in &restated {
            let row: Option<(String, String, String, String, String)> = tx
                .query_row(
                    "SELECT health, realm, zone, scene, detail FROM character_states \
                     WHERE session = ?1 AND character = ?2",
                    params![session, character],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            let Some((health, realm, zone, scene, detail)) = row else {
                continue;
            };
            tx.execute(
                "INSERT INTO state_history (session, character, health, realm, zone, scene, detail, reason, changed_at, at_seq) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![session, character, health, realm, zone, scene, detail, reason, now, at_seq],
            )?;
        }
    }
    report.restated = restated;
    Ok(())
}

fn distinct_keys(rows: &[(i64, Key)]) -> Vec<Key> {
    let mut keys: Vec<Key> = Vec::new();
    for (_, k) in rows {
        if !keys.contains(k) {
            keys.push(k.clone());
        }
    }
    keys
}

/// 把一组发言扩成「这几句话」：沿 `superseded_by` 把被它们顶替的旧版本也算进来。
///
/// 手改留下的旧版本、挑候选换下的旧行，说的是同一句话；那句话名下的账记在
/// 当时那一行的 id 上。删掉现在这一版，旧版本记的账也该一起撤。
fn with_lineage(tx: &Transaction<'_>, turns: &[String]) -> rusqlite::Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for t in turns {
        if !out.contains(t) {
            out.push(t.clone());
        }
    }
    let mut stmt = tx.prepare("SELECT id FROM turns WHERE superseded_by = ?1")?;
    let mut at = 0;
    while at < out.len() && out.len() < 4096 {
        let id = out[at].clone();
        at += 1;
        let older = stmt
            .query_map(params![id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for o in older {
            if !out.contains(&o) {
                out.push(o);
            }
        }
    }
    Ok(out)
}

/// 撤掉这组发言记的账，并按剩余流水重算受影响的字段（契约 §5.3）。
pub(super) fn retract(
    tx: &Transaction<'_>,
    session: &str,
    turns: &[String],
    policy: RetractPolicy,
    reason: &str,
) -> rusqlite::Result<RetractReport> {
    let turns = &with_lineage(tx, turns)?;
    let (journaled, rows) = rows_for_turns(tx, session, turns, false, policy)?;
    let mut report = RetractReport {
        journaled,
        rows: rows.len(),
        ..RetractReport::default()
    };
    if rows.is_empty() {
        return Ok(report);
    }
    let now = now_ms();
    for (id, _) in &rows {
        tx.execute(
            "UPDATE state_journal SET retracted_at = ?2 WHERE id = ?1",
            params![id, now],
        )?;
    }
    recompute_keys(tx, session, &distinct_keys(&rows), reason, &mut report)?;
    Ok(report)
}

/// 撤回的反面：恢复软删除的发言时清掉它们流水的 `retracted_at`，同样重算（§5.6）。
///
/// 一条流水有多条来源时，只要还有一条来源仍是删除状态就不恢复：契约说「来源里
/// 只要有一条被删，整次写入撤回」，恢复其中一条不改变这一点。
pub(super) fn unretract(
    tx: &Transaction<'_>,
    session: &str,
    turns: &[String],
    policy: RetractPolicy,
    reason: &str,
) -> rusqlite::Result<RetractReport> {
    let turns = &with_lineage(tx, turns)?;
    let (journaled, rows) = rows_for_turns(tx, session, turns, true, policy)?;
    let mut keep: Vec<(i64, Key)> = Vec::new();
    for (id, key) in rows {
        let mut other_gone = 0;
        {
            let mut stmt = tx.prepare(
                "SELECT s.turn FROM state_journal_sources s JOIN turns t ON t.id = s.turn \
                 WHERE s.journal_id = ?1 AND t.superseded_by <> ''",
            )?;
            let ids = stmt.query_map(params![id], |r| r.get::<_, String>(0))?;
            for t in ids {
                if !turns.contains(&t?) {
                    other_gone += 1;
                }
            }
        }
        if other_gone == 0 {
            keep.push((id, key));
        }
    }
    let mut report = RetractReport {
        journaled,
        rows: keep.len(),
        ..RetractReport::default()
    };
    if keep.is_empty() {
        return Ok(report);
    }
    for (id, _) in &keep {
        tx.execute(
            "UPDATE state_journal SET retracted_at = NULL WHERE id = ?1",
            params![id],
        )?;
    }
    recompute_keys(tx, session, &distinct_keys(&keep), reason, &mut report)?;
    Ok(report)
}

/// 给这一场 `since` 之后、还没有任何来源的角色自改流水挂上一条来源发言。
///
/// 角色在回复落库之前就动了的那几样（工具里的离开追随、自述移动、`timing=now`
/// 的自身状态）写的时候还没有回复的 id；回复落库后由聊天循环补上。
pub(super) fn attach_orphans(
    tx: &Transaction<'_>,
    session: &str,
    since: i64,
    turn: &str,
) -> rusqlite::Result<usize> {
    if turn.trim().is_empty() {
        return Ok(0);
    }
    tx.execute(
        "INSERT OR IGNORE INTO state_journal_sources (journal_id, turn) \
         SELECT j.id, ?3 FROM state_journal j \
         WHERE j.session = ?1 AND j.id > ?2 AND j.actor = 'self' \
           AND NOT EXISTS (SELECT 1 FROM state_journal_sources s WHERE s.journal_id = j.id)",
        params![session, since, turn],
    )
}

/// 地点改名时把流水里的位置一并改掉，不然撤回会把旧名字写回去。
///
/// `level` 是被改名那一段（0 界、1 域、2 场、3 处），`guards` 是它上面几段必须
/// 相等的值（与 `character_states` 的改名条件同一口径）。
pub(super) fn rename_position(
    tx: &Transaction<'_>,
    session: &str,
    level: usize,
    guards: &[(usize, &str)],
    old_name: &str,
    new_name: &str,
) -> rusqlite::Result<usize> {
    const KEYS: [&str; 4] = ["realm", "zone", "scene", "detail"];
    let Some(target) = KEYS.get(level) else {
        return Ok(0);
    };
    let rows: Vec<(i64, Option<String>, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, before_json, after_json FROM state_journal \
             WHERE session = ?1 AND table_name = 'character_states' AND field = 'position'",
        )?;
        let it = stmt.query_map(params![session], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let fix = |raw: &Option<String>| -> Option<String> {
        let mut v: Json = serde_json::from_str(raw.as_deref()?).ok()?;
        let obj = v.as_object_mut()?;
        let ok = guards.iter().all(|(i, want)| {
            KEYS.get(*i)
                .and_then(|k| obj.get(*k))
                .and_then(Json::as_str)
                == Some(*want)
        });
        if !ok || obj.get(*target).and_then(Json::as_str) != Some(old_name) {
            return None;
        }
        obj.insert((*target).to_string(), Json::String(new_name.to_string()));
        Some(v.to_string())
    };
    let mut n = 0;
    for (id, before, after) in rows {
        let b = fix(&before);
        let a = fix(&after);
        if b.is_none() && a.is_none() {
            continue;
        }
        tx.execute(
            "UPDATE state_journal SET before_json = ?2, after_json = ?3 WHERE id = ?1",
            params![id, b.or(before), a.or(after)],
        )?;
        n += 1;
    }
    Ok(n)
}

/// 这一场流水的最大 id（没有流水为 0）。聊天循环拿它当「从这里之后」的标记。
pub(super) fn head(tx: &Transaction<'_>, session: &str) -> rusqlite::Result<i64> {
    tx.query_row(
        "SELECT COALESCE(MAX(id), 0) FROM state_journal WHERE session = ?1",
        params![session],
        |r| r.get(0),
    )
}

/// 一行流水，给测试与排查看。
#[derive(Debug, Clone, PartialEq)]
pub struct JournalEntry {
    /// 流水号。
    pub id: i64,
    /// 谁写的（`self` / `approved` / `state_llm` / `bg` / `user` / `system`）。
    pub actor: String,
    /// 哪张表。
    pub table_name: String,
    /// 哪一行（角色 id，或关系的 `owner/target`）。
    pub row_key: String,
    /// 哪个字段。
    pub field: String,
    /// 改前（`None` = 这一行还不存在）。
    pub before: Option<Json>,
    /// 改后（`None` = 这一行被删掉）。
    pub after: Option<Json>,
    /// 来源发言。
    pub sources: Vec<String>,
    /// 是否已撤回。
    pub retracted: bool,
}

pub(super) fn entries(tx: &Transaction<'_>, session: &str) -> rusqlite::Result<Vec<JournalEntry>> {
    let mut stmt = tx.prepare(
        "SELECT id, actor, table_name, row_key, field, before_json, after_json, retracted_at IS NOT NULL \
         FROM state_journal WHERE session = ?1 ORDER BY id",
    )?;
    let parse =
        |s: Option<String>| -> Option<Json> { s.and_then(|s| serde_json::from_str(&s).ok()) };
    let rows = stmt
        .query_map(params![session], |r| {
            Ok(JournalEntry {
                id: r.get(0)?,
                actor: r.get(1)?,
                table_name: r.get(2)?,
                row_key: r.get(3)?,
                field: r.get(4)?,
                before: parse(r.get(5)?),
                after: parse(r.get(6)?),
                sources: Vec::new(),
                retracted: r.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::with_capacity(rows.len());
    let mut src =
        tx.prepare("SELECT turn FROM state_journal_sources WHERE journal_id = ?1 ORDER BY rowid")?;
    for mut e in rows {
        e.sources = src
            .query_map(params![e.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        out.push(e);
    }
    Ok(out)
}

fn store_err(e: rusqlite::Error) -> super::StoreError {
    super::StoreError::Sqlite(e.to_string())
}

impl super::SqliteCharacterMemoryRepository {
    fn journal_tx<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T>,
    ) -> Result<T, super::StoreError> {
        let mut conn = self
            .conn()
            .map_err(|e| super::StoreError::Sqlite(e.to_string()))?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(store_err)?;
        let out = f(&tx).map_err(store_err)?;
        tx.commit().map_err(store_err)?;
        Ok(out)
    }

    /// ⭐ 撤掉这组发言记的账，按剩余流水重算受影响的字段（契约 §5.3）。
    ///
    /// 只动流水与它管的三样（状态字段、关系、位置）；追随者位置由调用方随后
    /// 重新对齐。`reason` 写进为健康 / 位置变了的角色追加的那行状态历史。
    pub fn retract_turns(
        &self,
        session: &dio_core::session::SessionId,
        turns: &[String],
        policy: RetractPolicy,
        reason: &str,
    ) -> Result<RetractReport, super::StoreError> {
        self.journal_tx(|tx| retract(tx, session.as_str(), turns, policy, reason))
    }

    /// 恢复软删除的发言之后调用：清掉它们流水的撤回标记，同样重算（§5.6）。
    pub fn unretract_turns(
        &self,
        session: &dio_core::session::SessionId,
        turns: &[String],
        policy: RetractPolicy,
        reason: &str,
    ) -> Result<RetractReport, super::StoreError> {
        self.journal_tx(|tx| unretract(tx, session.as_str(), turns, policy, reason))
    }

    /// 这一场流水的最大 id（没有流水为 0）。
    pub fn state_journal_head(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<i64, super::StoreError> {
        self.journal_tx(|tx| head(tx, session.as_str()))
    }

    /// 给 `since` 之后还没有来源的角色自改流水挂上来源发言（见 [`attach_orphans`]）。
    pub fn attach_state_journal_orphans(
        &self,
        session: &dio_core::session::SessionId,
        since: i64,
        turn: &str,
    ) -> Result<usize, super::StoreError> {
        self.journal_tx(|tx| attach_orphans(tx, session.as_str(), since, turn))
    }

    /// 这些发言里已经删掉的（写闸同一个判据，见 [`dead_turns`]）。后台任务落地前
    /// 可以先问一句，省掉一次注定被拒的写入；真正的保证仍在写入事务里。
    pub fn dead_source_turns(&self, turns: &[String]) -> Result<Vec<String>, super::StoreError> {
        self.journal_tx(|tx| dead_turns(tx, turns))
    }

    /// 这一场的全部流水，按写入先后。
    pub fn state_journal(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<Vec<JournalEntry>, super::StoreError> {
        self.journal_tx(|tx| entries(tx, session.as_str()))
    }

    /// 这一场有没有仍然生效、且来自某条发言的流水。退回旧快照之前要问：有的话，
    /// 整场覆盖会把这些账一起冲掉。
    pub fn has_live_turn_journal(
        &self,
        session: &dio_core::session::SessionId,
    ) -> Result<bool, super::StoreError> {
        self.journal_tx(|tx| {
            tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM state_journal j \
                 JOIN state_journal_sources s ON s.journal_id = j.id \
                 WHERE j.session = ?1 AND j.retracted_at IS NULL)",
                params![session.as_str()],
                |r| r.get::<_, bool>(0),
            )
        })
    }
}
