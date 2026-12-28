//! 流水账第三期（v49）：世界结算、世界时钟、幕、地图、待审提议、章节、设定集。
//!
//! 与第一、二期同一本流水账、同一个写入口（[`super::state_journal::commit`]）、
//! 同一个撤回 / 恢复入口。这里只管「这几张表的一行怎么读成一个值、怎么把一个值
//! 写回去」，记账、写闸、按剩余流水重算都在 `state_journal` 里。
//!
//! # 单位
//!
//! * **按行**（结算点、幕、地图节点、地点互通、待审地图提议、待审状态提议、章节、
//!   设定条目开关）：`field = *`，值 = 这一行全部列（按列名的对象），`null` = 没有
//!   这一行。一次写入一行流水，撤回以一次写入为单位：新建 → 删行，更新 → 退回上一版，
//!   删除 → 行回来。
//! * **单值字段**（世界时钟）：`row_key` = 场次，字段 `in_story_time`，值 =
//!   `{in_story_time, updated_at_turn}`（一次拨钟两列一起记）。重算 = 最后一条未撤回
//!   流水的 `after`；全部撤回则最早一条的 `before`。
//! * **设定集版本链**（`lore_revisions`）：与卡片修订链同一个做法，值 = 版本号，
//!   只被已撤回流水写出的版本藏起（v49 `lore_revisions.retracted_at`）。见
//!   `state_journal::sync_lore_versions`。

use rusqlite::types::Value;
use rusqlite::{params_from_iter, OptionalExtension, Transaction};
use serde_json::{Map, Value as Json};

/// 世界结算点：`row_key` = 轮次。
pub(super) const T_SETTLEMENTS: &str = "world_settlements";
/// 世界时钟：`row_key` = 场次，字段 [`CLOCK_FIELD`]。
pub(super) const T_CLOCK: &str = "world_clock";
/// 世界时钟记账的字段。
pub(super) const CLOCK_FIELD: &str = "in_story_time";
/// 幕：`row_key` = 幕序号。
pub(super) const T_ACTS: &str = "story_acts";
/// 地图节点：`row_key` = 节点 id。
pub(super) const T_MAP: &str = "map_states";
/// 地点是否与上层互通：`row_key` = `界/域/场/处` 路径。
pub(super) const T_ACOUSTICS: &str = "place_acoustics";
/// 待审地图提议（含角色移动请求）：`row_key` = 提议 id。
pub(super) const T_PENDING_MAP: &str = "pending_map_changes";
/// 待审状态提议：`row_key` = 提议 id。
pub(super) const T_PENDING_STATE: &str = "pending_state_changes";
/// 章节：`row_key` = 章节 id；值里另带 `turns`（章节圈定的发言）。
pub(super) const T_CHAPTERS: &str = "chapters";
/// 设定集版本链：`row_key` = [`LORE_KEY`]，值 = 版本号。
pub(super) const T_LORE: &str = "lore_revisions";
/// 设定集版本链在流水里的 `row_key`（一场一条链）。
pub(super) const LORE_KEY: &str = "lorebook";
/// 设定条目开关：`row_key` = 条目 id。
pub(super) const T_LORE_ENABLED: &str = "lore_entry_enabled";

/// 一张按行记账的表。
struct Spec {
    table: &'static str,
    /// 认行的那一列（与 `session` 一起）。
    key: &'static str,
    /// 认行的那一列是整数。
    key_int: bool,
    /// 记进值里的列。
    cols: &'static [&'static str],
    /// `ON CONFLICT` 的目标。
    conflict: &'static str,
}

const SPECS: [Spec; 8] = [
    Spec {
        table: T_SETTLEMENTS,
        key: "round_index",
        key_int: true,
        cols: &["turn_id", "at_ms"],
        conflict: "session, round_index",
    },
    Spec {
        table: T_CLOCK,
        key: "session",
        key_int: false,
        cols: &["in_story_time", "updated_at_turn"],
        conflict: "session",
    },
    Spec {
        table: T_ACTS,
        key: "act_index",
        key_int: true,
        cols: &["title", "started_at_turn"],
        conflict: "session, act_index",
    },
    Spec {
        table: T_MAP,
        key: "id",
        key_int: false,
        cols: &[
            "layer",
            "parent_id",
            "name",
            "description",
            "status",
            "source",
            "created_at",
        ],
        conflict: "session, id",
    },
    Spec {
        table: T_ACOUSTICS,
        key: "path",
        key_int: false,
        cols: &["id", "open_to_parent"],
        conflict: "session, path",
    },
    Spec {
        table: T_PENDING_MAP,
        key: "id",
        key_int: true,
        cols: &[
            "layer",
            "action",
            "parent_id",
            "name",
            "reason",
            "kind",
            "requested_by",
            "proposed_at",
        ],
        conflict: "id",
    },
    Spec {
        table: T_PENDING_STATE,
        key: "id",
        key_int: true,
        cols: &[
            "target_id",
            "field",
            "before_value",
            "after_value",
            "reason",
            "proposed_by",
            "proposed_at",
            "source_turn",
        ],
        conflict: "id",
    },
    Spec {
        table: T_CHAPTERS,
        key: "id",
        key_int: false,
        cols: &[
            "level",
            "parent",
            "title",
            "summary",
            "summary_basis",
            "memory_basis",
            "created_at",
        ],
        conflict: "id",
    },
];

/// 设定条目开关单列一份：它的值只有一列，读写与上面相同。
const LORE_ENABLED: Spec = Spec {
    table: T_LORE_ENABLED,
    key: "entry_id",
    key_int: false,
    cols: &["enabled"],
    conflict: "session, entry_id",
};

fn spec(table: &str) -> Option<&'static Spec> {
    if table == T_LORE_ENABLED {
        return Some(&LORE_ENABLED);
    }
    SPECS.iter().find(|s| s.table == table)
}

/// 这张表是不是第三期按值读写的表（设定集版本链不算：它按流水重新标记藏起的版本）。
pub(super) fn is_world_table(table: &str) -> bool {
    spec(table).is_some()
}

fn key_value(spec: &Spec, row_key: &str) -> Value {
    if spec.key_int {
        row_key
            .parse::<i64>()
            .map(Value::Integer)
            .unwrap_or_else(|_| Value::Text(row_key.to_string()))
    } else {
        Value::Text(row_key.to_string())
    }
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

fn from_json(v: Option<&Json>) -> Value {
    match v {
        None | Some(Json::Null) => Value::Null,
        Some(Json::Bool(b)) => Value::Integer(i64::from(*b)),
        Some(Json::Number(n)) => n
            .as_i64()
            .map(Value::Integer)
            .or_else(|| n.as_f64().map(Value::Real))
            .unwrap_or(Value::Null),
        Some(Json::String(s)) => Value::Text(s.clone()),
        Some(other) => Value::Text(other.to_string()),
    }
}

/// 读一行的当前值；没有这一行时为 `None`。
pub(super) fn read_row(
    tx: &Transaction<'_>,
    session: &str,
    table: &str,
    row_key: &str,
) -> rusqlite::Result<Option<Json>> {
    let Some(spec) = spec(table) else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT {} FROM {} WHERE session = ?1 AND {} = ?2",
        spec.cols.join(", "),
        spec.table,
        spec.key
    );
    let values: Option<Vec<Value>> = tx
        .query_row(
            &sql,
            params_from_iter([Value::Text(session.to_string()), key_value(spec, row_key)]),
            |r| {
                let mut out = Vec::with_capacity(spec.cols.len());
                for i in 0..spec.cols.len() {
                    out.push(r.get::<_, Value>(i)?);
                }
                Ok(out)
            },
        )
        .optional()?;
    let Some(values) = values else {
        return Ok(None);
    };
    let mut obj = Map::new();
    for (name, v) in spec.cols.iter().zip(values) {
        obj.insert((*name).to_string(), to_json(v));
    }
    if spec.table == T_CHAPTERS {
        let mut stmt =
            tx.prepare("SELECT turn FROM chapter_turns WHERE chapter = ?1 ORDER BY turn")?;
        let turns = stmt
            .query_map([row_key], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        obj.insert(
            "turns".into(),
            Json::Array(turns.into_iter().map(Json::String).collect()),
        );
    }
    Ok(Some(Json::Object(obj)))
}

/// 把一行写成给定的值：`None` = 删掉这一行，否则按列 upsert。
pub(super) fn write_row(
    tx: &Transaction<'_>,
    session: &str,
    table: &str,
    row_key: &str,
    value: Option<&Json>,
) -> rusqlite::Result<()> {
    let Some(spec) = spec(table) else {
        return Ok(());
    };
    let key = key_value(spec, row_key);
    match value {
        None => {
            tx.execute(
                &format!(
                    "DELETE FROM {} WHERE session = ?1 AND {} = ?2",
                    spec.table, spec.key
                ),
                params_from_iter([Value::Text(session.to_string()), key]),
            )?;
            if spec.table == T_CHAPTERS {
                tx.execute("DELETE FROM chapter_turns WHERE chapter = ?1", [row_key])?;
            }
        }
        Some(v) => {
            let mut names: Vec<&str> = vec!["session"];
            let mut all: Vec<Value> = vec![Value::Text(session.to_string())];
            if spec.key != "session" {
                names.push(spec.key);
                all.push(key);
            }
            // 值里缺的列不写（交给列默认值 / 保留现值），只写记下来的那几列。
            let mut set: Vec<&str> = Vec::new();
            for col in spec.cols {
                if let Some(x) = v.get(*col) {
                    names.push(col);
                    all.push(from_json(Some(x)));
                    set.push(col);
                }
            }
            let marks = (1..=names.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let updates = if set.is_empty() {
                format!("{0} = excluded.{0}", spec.key)
            } else {
                set.iter()
                    .map(|c| format!("{c} = excluded.{c}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            tx.execute(
                &format!(
                    "INSERT INTO {} ({}) VALUES ({marks}) ON CONFLICT({}) DO UPDATE SET {updates}",
                    spec.table,
                    names.join(", "),
                    spec.conflict
                ),
                params_from_iter(all),
            )?;
            if spec.table == T_CHAPTERS {
                if let Some(turns) = v.get("turns").and_then(Json::as_array) {
                    tx.execute("DELETE FROM chapter_turns WHERE chapter = ?1", [row_key])?;
                    for t in turns.iter().filter_map(Json::as_str) {
                        tx.execute(
                            "INSERT OR IGNORE INTO chapter_turns (chapter, turn) VALUES (?1, ?2)",
                            [row_key, t],
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}
