//! The chapter-tree save and the runtime switch.
//!
//! # Why this is a separate suite from `lore_ui.rs`
//!
//! That file tests the compatibility write (`set_world`), which maps one canon
//! and one rules box onto a single chapter. This one tests the write the tree
//! page actually makes: a whole book of chapters and entries, with the ids the
//! page names carried over and the ids it does not name minted by the store.
//! It also tests the switch, and the one property the whole override design
//! rests on — that toggling an entry moves no version.
//!
//! # The failure this exists to prevent
//!
//! A page that renumbered its entries on every save would silently orphan every
//! runtime switch: the toggle would still say "off" for an id that now belongs
//! to a different rule, or to nothing at all. So the id is the thing under
//! test, not the prose.

use std::path::PathBuf;

use dio_app::lore_ui::{
    save_world, set_entry_enabled, view_world, WorldChapterInput, WorldEntryInput,
};
use dio_lorebook::lorebook::{EnabledOverrideStore, LorebookStore};
use dio_store::SqliteCharacterMemoryRepository;

fn store() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "dio_lore_ui_chapters_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("world.db")
}

fn entry(id: &str, name: &str, content: &str, keys: &[&str]) -> WorldEntryInput {
    WorldEntryInput {
        id: id.to_owned(),
        name: name.to_owned(),
        content: content.to_owned(),
        keys: keys.iter().map(|k| k.to_string()).collect(),
    }
}

fn chapter(id: &str, title: &str, entries: Vec<WorldEntryInput>) -> WorldChapterInput {
    WorldChapterInput {
        id: id.to_owned(),
        title: title.to_owned(),
        entries,
    }
}

#[test]
fn saving_the_tree_writes_it_back_the_same_shape_at_a_new_version() {
    // The round trip a page relies on: what it sends is what it reads, in the
    // order it sent it, with the ids it sent. A save that reordered the tree
    // would make a collapse-and-drag feel like it had been ignored.
    let db = store();
    let chapters = vec![
        chapter(
            "ch_geo",
            "地理",
            vec![
                entry("e_mountain", "北境", "北境多山。", &["北境", "山"]),
                entry("e_river", "南方", "南方水路纵横。", &["南方", "水"]),
            ],
        ),
        chapter(
            "ch_power",
            "势力",
            vec![entry("e_wei", "魏国", "魏国危在旦夕。", &["魏国"])],
        ),
    ];

    let version = save_world(&db, &chapters, "as authored").expect("save");
    assert_eq!(version, 0, "the first version is 0");

    let v = view_world(&db).expect("read back");
    assert!(v.present);
    assert_eq!(v.chapters.len(), 2, "both chapters survive");
    assert_eq!(v.chapters[0].id, "ch_geo");
    assert_eq!(v.chapters[0].title, "地理");
    let geo: Vec<(String, String, String, Vec<String>)> = v.chapters[0]
        .entries
        .iter()
        .map(|e| {
            (
                e.id.clone(),
                e.name.clone(),
                e.content.clone(),
                e.keys.clone(),
            )
        })
        .collect();
    assert_eq!(
        geo,
        vec![
            (
                "e_mountain".to_owned(),
                "北境".to_owned(),
                "北境多山。".to_owned(),
                vec!["北境".to_owned(), "山".to_owned()],
            ),
            (
                "e_river".to_owned(),
                "南方".to_owned(),
                "南方水路纵横。".to_owned(),
                vec!["南方".to_owned(), "水".to_owned()],
            ),
        ]
    );
    assert_eq!(v.chapters[1].id, "ch_power");
    assert_eq!(v.chapters[1].entries[0].keys, vec!["魏国".to_owned()]);
}

#[test]
fn a_second_save_is_a_new_version_and_keeps_the_ids_it_named() {
    // The property the runtime switch depends on: an entry the page is editing
    // keeps its id, so the override that addresses it still addresses it after
    // the prose changes.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");

    let version = save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry(
                "e_mountain",
                "北境",
                "北境多山，且常年积雪。",
                &["北境"],
            )],
        )],
        "改主意了",
    )
    .expect("v1");
    assert_eq!(version, 1, "each save is a new version");

    let v = view_world(&db).expect("read");
    assert_eq!(v.history.len(), 2, "two versions on the chain");
    assert_eq!(v.history[0].version, 1, "newest first");
    let entry = &v.chapters[0].entries[0];
    assert_eq!(entry.id, "e_mountain", "the id survives the edit");
    assert_eq!(entry.content, "北境多山，且常年积雪。");
    assert_eq!(entry.keys, vec!["北境".to_owned()]);
}

#[test]
fn an_entry_the_page_adds_gets_a_stable_id_from_the_store() {
    // The page has no id for a row it is adding, so the store mints one. The
    // id must not collide with an existing entry, and a second save that names
    // it must keep it rather than minting a third.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");

    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![
                entry("e_mountain", "北境", "北境多山。", &[]),
                entry("", "南方", "南方水路纵横。", &[]),
            ],
        )],
        "加一条",
    )
    .expect("v1");

    let v = view_world(&db).expect("read");
    let ids: Vec<&str> = v.chapters[0]
        .entries
        .iter()
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(ids[0], "e_mountain");
    assert!(!ids[1].is_empty(), "a new entry gets an id");
    assert_ne!(ids[1], "e_mountain", "and it is not one already in use");
    assert_eq!(ids[1], "lore_0002", "the same generator the CLI uses");

    // Naming the minted id on the next save keeps it.
    let minted = ids[1].to_owned();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![
                entry("e_mountain", "北境", "北境多山。", &[]),
                entry(&minted, "南方", "南方水路纵横。", &["南方"]),
            ],
        )],
        "v2",
    )
    .expect("v2");
    let v = view_world(&db).expect("read");
    assert_eq!(v.chapters[0].entries[1].id, minted, "the minted id is kept");
    assert_eq!(v.chapters[0].entries[1].keys, vec!["南方".to_owned()]);
}

#[test]
fn a_new_chapter_gets_an_id_and_keeps_it_on_the_next_save() {
    // A chapter the page adds has no id either, and the same stability applies:
    // the page will address it by id to rename or delete it.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");

    save_world(
        &db,
        &[
            chapter(
                "ch_geo",
                "地理",
                vec![entry("e_mountain", "北境", "北境多山。", &[])],
            ),
            chapter("", "势力", vec![entry("", "魏国", "魏国危在旦夕。", &[])]),
        ],
        "加一章",
    )
    .expect("v1");

    let v = view_world(&db).expect("read");
    assert_eq!(v.chapters.len(), 2);
    assert_eq!(v.chapters[1].title, "势力");
    assert!(!v.chapters[1].id.is_empty(), "a new chapter gets an id");
    assert_ne!(v.chapters[1].id, "ch_geo");
    let chapter_id = v.chapters[1].id.clone();
    let entry_id = v.chapters[1].entries[0].id.clone();
    assert!(!entry_id.is_empty());

    save_world(
        &db,
        &[
            chapter(
                "ch_geo",
                "地理",
                vec![entry("e_mountain", "北境", "北境多山。", &[])],
            ),
            chapter(
                &chapter_id,
                "势力",
                vec![entry(&entry_id, "魏国", "魏国危在旦夕。", &["魏国"])],
            ),
        ],
        "v2",
    )
    .expect("v2");
    let v = view_world(&db).expect("read");
    assert_eq!(v.chapters[1].id, chapter_id, "the chapter id is kept");
    assert_eq!(v.chapters[1].entries[0].id, entry_id, "and the entry's");
}

#[test]
fn a_book_that_says_nothing_is_refused() {
    // The distinction `Lorebook::is_empty` exists for, and the reason
    // `set_world` refuses a blank box. A saved-but-empty world and a world that
    // was never written produce the same prompt, so the author could not tell
    // the two apart.
    let db = store();
    let err = save_world(&db, &[], "清空").expect_err("no chapters");
    assert!(err.contains("不能为空"), "the message says why: {err}");

    let err = save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("", "北境", "   ", &[])],
        )],
        "空白",
    )
    .expect_err("blank content");
    assert!(err.contains("不能为空"), "the message says why: {err}");

    let v = view_world(&db).expect("still readable");
    assert!(!v.present, "a refused save writes nothing");
}

#[test]
fn a_switch_is_not_a_version() {
    // The whole of the runtime-override design. The flag is keyed by entry id
    // and lives in its own table, so the chain does not move and a query still
    // sees the entry — a switch is not a deletion.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![
                entry("e_mountain", "北境", "北境多山。", &[]),
                entry("e_river", "南方", "南方水路纵横。", &[]),
            ],
        )],
        "v0",
    )
    .expect("v0");

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    set_entry_enabled(&db, "e_mountain", false).expect("switch off");

    assert_eq!(
        repo.read_entry_enabled("e_mountain")
            .expect("read override"),
        Some(false),
        "the override table holds the switch"
    );
    assert_eq!(
        repo.load_lore_revisions().expect("revisions").len(),
        1,
        "the version chain does not move"
    );
    let lore = repo.read_lorebook().expect("read");
    assert!(
        lore.entry("e_mountain").is_some(),
        "a query still sees the entry, because a switch is not a deletion"
    );
    let v = view_world(&db).expect("read");
    assert_eq!(v.enabled.get("e_mountain"), Some(&false));
    assert_eq!(
        v.enabled.get("e_river"),
        None,
        "untouched entries have no row, and read as on"
    );
}

#[test]
fn a_switch_can_be_turned_back_on_and_still_moves_no_version() {
    // `None` and `Some(true)` are the same effective answer and are kept apart
    // anyway: "never touched" and "turned back on" are different facts, and a
    // store that collapsed them could not say which happened.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");

    set_entry_enabled(&db, "e_mountain", false).expect("off");
    set_entry_enabled(&db, "e_mountain", true).expect("back on");

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    assert_eq!(
        repo.read_entry_enabled("e_mountain")
            .expect("read override"),
        Some(true)
    );
    assert_eq!(
        repo.load_lore_revisions().expect("revisions").len(),
        1,
        "two toggles are still not a version"
    );
}

#[test]
fn a_switch_for_an_entry_that_does_not_exist_is_refused() {
    // A row for an entry nobody wrote can never take effect, and it would read
    // as "off" for whatever entry later took that id.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");

    let err = set_entry_enabled(&db, "nope", false).expect_err("unknown id");
    assert!(err.contains("nope"), "the message names the id: {err}");
}

#[test]
fn a_switch_survives_a_rewrite_that_keeps_the_id() {
    // The property the id-stability rule exists for: the override outlives the
    // edit, because the toggle names an entry and the entry kept its name.
    let db = store();
    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry("e_mountain", "北境", "北境多山。", &[])],
        )],
        "v0",
    )
    .expect("v0");
    set_entry_enabled(&db, "e_mountain", false).expect("off");

    save_world(
        &db,
        &[chapter(
            "ch_geo",
            "地理",
            vec![entry(
                "e_mountain",
                "北境",
                "北境多山，且常年积雪。",
                &[],
            )],
        )],
        "v1",
    )
    .expect("v1");

    let v = view_world(&db).expect("read");
    assert_eq!(
        v.enabled.get("e_mountain"),
        Some(&false),
        "the switch is runtime state, not history"
    );
}
