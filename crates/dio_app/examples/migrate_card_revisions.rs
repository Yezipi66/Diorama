//! 一次性迁移：给老角色卡补 card_revisions 表 + baseline（v0）。
//!
//! 用法（对着真实 ~/.diorama 跑）：
//!   cargo run -p dio_app --example migrate_card_revisions
//!
//! 老库（v12 机制上线前建）没有 card_revisions 表，老角色（v0 卡）没有版本链。
//! 本脚本：① 兜底建表 ② 每个 .json 卡按 schema 迁移后补 baseline(v0)。幂等——
//! 已有 v0 的角色跳过。跑完即可删除本文件，不再留运行时兼容债。

use std::path::PathBuf;

use dio_core::card_field::card_content_hash;
use dio_core::card_revision::{CardRevision, CardRevisionStore};
use dio_store::SqliteCharacterMemoryRepository;

fn main() {
    let mut db_path = default_db_path();
    let mut cards_dir = default_cards_dir();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => {
                i += 1;
                db_path = PathBuf::from(args.get(i).unwrap_or_else(|| panic!("--db 需要路径")));
            }
            "--cards" => {
                i += 1;
                cards_dir =
                    PathBuf::from(args.get(i).unwrap_or_else(|| panic!("--cards 需要路径")));
            }
            _ => {}
        }
        i += 1;
    }

    println!("库:     {}", db_path.display());
    println!("卡目录: {}", cards_dir.display());

    let repo = SqliteCharacterMemoryRepository::open(&db_path).expect("开库失败");
    repo.ensure_card_revisions_table()
        .expect("建 card_revisions 表失败");

    let mut migrated = 0usize;
    let mut skipped = 0usize;
    for entry in std::fs::read_dir(&cards_dir).expect("卡目录读不到") {
        let entry = entry.expect("目录项读不到");
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        let id = stem.to_string();
        let is_card = id.starts_with("char_") || id.starts_with("user_");
        if !is_card {
            continue;
        }

        let character = dio_core::session::CharacterId::new(id.clone());
        // 已迁移（有 v0）跳过
        if let Ok(history) = repo.load_card_revisions(&character) {
            if history.iter().any(|r| r.version == 0) {
                println!("跳过 {id}（已有版本链）");
                skipped += 1;
                continue;
            }
        }

        // 读卡体 + schema 迁移
        let text = std::fs::read_to_string(&p).expect("读卡失败");
        let migration = dio_core::card_schema::migrate_card_json(&text)
            .unwrap_or_else(|e| panic!("{id} 迁移失败: {e:?}"));
        let mut card = migration.card;
        card.character_id = character.clone(); // 卡体 id 以文件名为准

        let revision = CardRevision::baseline(
            character,
            card.clone(),
            SqliteCharacterMemoryRepository::card_revision_now_millis(),
        );
        repo.insert_card_revision(&revision)
            .expect("写 baseline 失败");
        println!(
            "✓ {id}：补 baseline v0（{}），hash={}，卡体 {}→{}",
            card.core.name,
            card_content_hash(&card),
            migration.from,
            migration.to
        );
        migrated += 1;
    }

    println!("\n迁移完成：{migrated} 个角色补了 baseline，{skipped} 个已有版本链。");
}

/// The data root, or a message saying which variable would establish one.
///
/// This example rewrites real files, so guessing was never acceptable: the two
/// defaults used to fall back to `"."` when `HOME` was unset, which pointed a
/// migration at whatever directory the shell happened to be standing in.
fn data_root() -> PathBuf {
    dio_core::paths::data_dir().unwrap_or_else(|e| panic!("no data root: {e}"))
}

fn default_db_path() -> PathBuf {
    data_root().join(dio_core::paths::DEFAULT_STORE_FILE)
}

fn default_cards_dir() -> PathBuf {
    data_root().join(dio_core::paths::DEFAULT_CARDS_DIR)
}
