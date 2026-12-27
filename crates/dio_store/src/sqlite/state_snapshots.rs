//! 状态快照：每条新发言落库的那一刻，记下这一场所有角色的运行时状态。
//!
//! # 为什么要它
//!
//! 多选删除一段**连续到末尾**的消息时，那段消息带来的状态变化（位置、健康、
//! 情绪、关系……）也该一并撤回，回到删除区段第一条消息落库**之前**的样子。
//! 状态结算是异步的、可以由手动编辑覆盖，事后无法从发言反推；只能在当时拍下。
//!
//! # 拍什么
//!
//! `character_states` 与 `character_relationships` 两张表里这一场的全部行，
//! 按列名存成 JSON。列表从 `PRAGMA table_info` 读，不手写列名：两张表以后加列，
//! 快照自动跟上；恢复时只写当前表里还存在的列，旧快照里多出的列跳过。
//!
//! # 什么时候拍
//!
//! 只在**新发言**落库时（`append_turn`），和发言同一个事务。原地替换（改写、
//! 重跑）不拍：替换行占的是旧行的位置，它之前的状态就是旧行之前的状态 ——
//! 读的时候沿 `superseded_by` 链往回找旧行的快照（[`snapshot_for`]）。
//!
//! # 建表
//!
//! `CREATE TABLE IF NOT EXISTS`，每次用到时兜底建，不占 schema 版本号。

use rusqlite::types::Value;
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{Map, Value as Json};

const DDL: &str = "CREATE TABLE IF NOT EXISTS state_snapshots (
    turn_id  TEXT NOT NULL PRIMARY KEY,
    session  TEXT NOT NULL,
    payload  TEXT NOT NULL,
    taken_at TEXT NOT NULL DEFAULT (datetime('now'))
) STRICT;
CREATE INDEX IF NOT EXISTS idx_state_snapshots_session ON state_snapshots(session);";

/// 快照覆盖的表，以及每张表里「这一场」的列。
const TABLES: [(&str, &str); 2] = [
    ("character_states", "session"),
    ("character_relationships", "session"),
];

pub(super) fn ensure(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(DDL)
}

fn columns(tx: &Transaction<'_>, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(cols)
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

/// 这一场此刻的状态，序列化成 JSON。表不存在（极老的库）时那一项为空数组。
pub(super) fn capture(tx: &Transaction<'_>, session: &str) -> rusqlite::Result<String> {
    let mut out = Map::new();
    for (table, key) in TABLES {
        let cols = columns(tx, table)?;
        let mut rows_json = Vec::new();
        if !cols.is_empty() {
            let mut stmt = tx.prepare(&format!("SELECT * FROM {table} WHERE {key} = ?1"))?;
            let mut rows = stmt.query(params![session])?;
            while let Some(row) = rows.next()? {
                let mut obj = Map::new();
                for (i, col) in cols.iter().enumerate() {
                    obj.insert(col.clone(), to_json(row.get::<_, Value>(i)?));
                }
                rows_json.push(Json::Object(obj));
            }
        }
        out.insert(table.to_string(), Json::Array(rows_json));
    }
    Ok(Json::Object(out).to_string())
}

/// 新发言落库时调用：拍下它落库**之前**的状态。
pub(super) fn take(tx: &Transaction<'_>, session: &str, turn_id: &str) -> rusqlite::Result<()> {
    ensure(tx)?;
    let payload = capture(tx, session)?;
    tx.execute(
        "INSERT OR REPLACE INTO state_snapshots (turn_id, session, payload) VALUES (?1, ?2, ?3)",
        params![turn_id, session, payload],
    )?;
    Ok(())
}

/// 某条发言落库之前的快照。替换行没有自己的快照，沿「谁被它替换」往回找。
pub(super) fn snapshot_for(
    tx: &Transaction<'_>,
    turn_id: &str,
) -> rusqlite::Result<Option<(String, String)>> {
    ensure(tx)?;
    let mut current = turn_id.to_string();
    for _ in 0..64 {
        let found: Option<(String, String)> = tx
            .query_row(
                "SELECT session, payload FROM state_snapshots WHERE turn_id = ?1",
                params![current],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if found.is_some() {
            return Ok(found);
        }
        let older: Option<String> = tx
            .query_row(
                "SELECT id FROM turns WHERE superseded_by = ?1 ORDER BY seq DESC LIMIT 1",
                params![current],
                |r| r.get(0),
            )
            .optional()?;
        match older {
            Some(id) => current = id,
            None => return Ok(None),
        }
    }
    Ok(None)
}

/// 把这一场的状态整体换成快照里的样子，并给每个恢复的角色追加一行状态历史。
pub(super) fn restore(
    tx: &Transaction<'_>,
    session: &str,
    payload: &str,
    reason: &str,
) -> rusqlite::Result<usize> {
    let snap: Json = serde_json::from_str(payload)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    for (table, key) in TABLES {
        let cols = columns(tx, table)?;
        if cols.is_empty() {
            continue;
        }
        tx.execute(
            &format!("DELETE FROM {table} WHERE {key} = ?1"),
            params![session],
        )?;
        let Some(rows) = snap.get(table).and_then(Json::as_array) else {
            continue;
        };
        for row in rows {
            let Some(obj) = row.as_object() else { continue };
            let present: Vec<&String> = cols
                .iter()
                .filter(|c| obj.contains_key(c.as_str()))
                .collect();
            if present.is_empty() {
                continue;
            }
            let names = present
                .iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let marks = (1..=present.len())
                .map(|i| format!("?{i}"))
                .collect::<Vec<_>>()
                .join(", ");
            let values: Vec<Value> = present
                .iter()
                .map(|c| from_json(&obj[c.as_str()]))
                .collect();
            tx.execute(
                &format!("INSERT INTO {table} ({names}) VALUES ({marks})"),
                rusqlite::params_from_iter(values),
            )?;
        }
    }
    // 状态历史只追加：记下这次回滚，让「为什么位置变了」查得到。
    let mut restored = 0;
    //  轨迹（`scene_trail`）按 `at_seq` 排：回滚发生在「剩下的最后一条」之后。
    let at_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM turns WHERE session = ?1 AND superseded_by = ''",
        params![session],
        |r| r.get(0),
    )?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string();
    if let Some(rows) = snap.get("character_states").and_then(Json::as_array) {
        for row in rows {
            let s = |k: &str| row.get(k).and_then(Json::as_str).unwrap_or("").to_string();
            tx.execute(
                "INSERT INTO state_history (session, character, health, realm, zone, scene, detail, reason, changed_at, at_seq) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![session, s("character"), s("health"), s("realm"), s("zone"), s("scene"), s("detail"), reason, now, at_seq],
            )?;
            restored += 1;
        }
    }
    Ok(restored)
}
