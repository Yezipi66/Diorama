//! The world page's four operations.
//!
//! # Why this is a separate suite from `lore_command.rs`
//!
//! That file tests the CLI: subcommand parsing, terminal wording, exit codes.
//! This one tests the values a page renders, including the two distinctions the
//! prose hides — "no world yet" versus "a world that says nothing", and a
//! revert that appends versus one that rewinds.
//!
//! # The failure this exists to prevent
//!
//! A page is the one place an author can be *looking at* the world while
//! changing it. Two mistakes there are invisible in a CLI test and obvious on
//! screen: a reverted world that loses the version it replaced (so the mistake
//! that prompted the revert is gone forever), and a blank save that leaves a
//! project which silently tells the model nothing while looking exactly like one
//! that never had rules.

use std::path::PathBuf;

use dio_app::lore_ui::{arm_replay, revert_world, set_world, view_world, WorldView};

/// The world these cases read and write. One world per database is the
/// default, and the id only has to be stable across the calls inside a case.
fn world() -> dio_core::session::SessionId {
    dio_core::session::SessionId::new("story_00000001")
}

fn store() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "dio_lore_ui_{}_{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("world.db")
}

const CANON: &str = "魏国危在旦夕，蜀汉正在北伐。";
const RULES: &str = "钟楼敲十三下不是宵禁，是城破的信号。";

#[test]
fn a_project_with_no_world_says_so_rather_than_failing() {
    // A world nobody has written yet is a state a page can act on — it can
    // offer an editor. Reporting it as an error would make the page show a
    // failure on a project that is merely new.
    let v: WorldView = view_world(&store(), &world()).expect("a fresh project reads");

    assert!(!v.present, "nothing has been written, so there is no world");
    assert!(v.chapters.is_empty());
    assert!(
        v.history.is_empty(),
        "no versions, because nothing was written"
    );
}

#[test]
fn writing_a_world_makes_it_present_and_readable() {
    let db = store();
    let written = set_world(&db, &world(), CANON, Some(RULES), "as authored").expect("write");

    assert_eq!(written, 0, "the first version is 0");
    let v = view_world(&db, &world()).expect("read back");
    assert!(v.present);
    let entries: Vec<String> = v
        .chapters
        .iter()
        .flat_map(|c| c.entries.iter().map(|e| e.content.clone()))
        .collect();
    assert_eq!(entries[0], CANON);
    assert_eq!(entries.get(1).map(String::as_str), Some(RULES));
}

#[test]
fn a_blank_world_is_refused() {
    // The distinction `Lorebook::is_empty` exists for. A saved-but-empty
    // world and a world that was never written produce the same prompt — the
    // model is told nothing either way — so a page that let an author save blank
    // would leave them unable to tell which state they are in.
    let db = store();
    let err =
        set_world(&db, &world(), "   ", Some("  \n "), "cleared").expect_err("blank is refused");
    // 页面会在这句前面加「保存失败：」，所以这里只留可执行的结论，
    // 不追加「没有规则的世界不是世界」这类比喻。
    assert_eq!(err, "设定集不能为空");

    let v = view_world(&db, &world()).expect("still readable");
    assert!(!v.present, "a refused save leaves the project as it was");
}

#[test]
fn rules_alone_are_a_world() {
    // Detail without a canon is still something the model must be told, so
    // refusing it would mean the page silently drops a field it offers.
    let db = store();
    set_world(&db, &world(), "", Some(RULES), "detail only").expect("rules alone");
    assert!(view_world(&db, &world()).expect("read").present);
}

#[test]
fn each_save_is_a_new_version_and_the_history_is_newest_first() {
    let db = store();
    set_world(&db, &world(), "第一版", None, "起点").expect("v0");
    set_world(&db, &world(), "第二版", None, "改主意了").expect("v1");
    set_world(&db, &world(), "第三版", None, "又改回来").expect("v2");

    let v = view_world(&db, &world()).expect("read");
    let versions: Vec<u64> = v.history.iter().map(|h| h.version).collect();
    assert_eq!(
        versions,
        vec![2, 1, 0],
        "newest first, so a page renders the current one at the top unreversed"
    );
    let current: String = v
        .chapters
        .iter()
        .flat_map(|c| c.entries.iter())
        .next()
        .unwrap()
        .content
        .clone();
    assert_eq!(current, "第三版", "the current world is the last write");
}

#[test]
fn reverting_appends_rather_than_rewinding() {
    // The property that makes a version chain worth having. A revert that
    // rewound would delete the mistake that prompted it, and the revert itself
    // would be un-undoable.
    let db = store();
    set_world(&db, &world(), "原始设定", None, "起点").expect("v0");
    set_world(&db, &world(), "写错了", None, "笔误").expect("v1");
    set_world(&db, &world(), "更错", None, "另一个笔误").expect("v2");

    let reverted_to = revert_world(&db, &world(), 0, "回到起点").expect("revert");

    assert_eq!(reverted_to, 3, "a revert is a new version, not a jump back");
    let v = view_world(&db, &world()).expect("read");
    let restored: String = v
        .chapters
        .iter()
        .flat_map(|c| c.entries.iter())
        .next()
        .unwrap()
        .content
        .clone();
    assert_eq!(restored, "原始设定", "the world is back to v0");
    assert_eq!(v.history.len(), 4, "v1 and v2 are still readable");
    assert!(
        v.history.iter().any(|h| {
            h.chapters
                .iter()
                .flat_map(|c| c.entries.iter())
                .any(|e| e.content == "写错了")
        }),
        "the mistake that prompted the revert must still be there"
    );
}

#[test]
fn reverting_to_a_version_that_does_not_exist_is_refused() {
    // Explicitly refused, not treated as an empty world. Otherwise "go back
    // to my original" silently becomes "become a world with no rules", and the
    // author cannot tell those two apart — they both read as nothing there.
    let db = store();
    set_world(&db, &world(), CANON, None, "只有 v0").expect("v0");

    let err = revert_world(&db, &world(), 9, "").expect_err("there is no v9");
    assert!(
        err.contains('9'),
        "the message names the version asked for: {err}"
    );

    let after: WorldView = view_world(&db, &world()).expect("read");
    let first: String = after
        .chapters
        .iter()
        .flat_map(|c| c.entries.iter())
        .next()
        .unwrap()
        .content
        .clone();
    assert_eq!(first, CANON, "a refused revert changes nothing");
}

#[test]
fn a_reason_is_recorded_even_when_the_author_gives_none() {
    // The chain is only auditable if every entry says why. An empty reason would
    // make "the author did not say" indistinguishable from "we lost the reason".
    let db = store();
    set_world(&db, &world(), CANON, None, "").expect("no reason given");

    let v = view_world(&db, &world()).expect("read");
    assert!(!v.history[0].reason.trim().is_empty());
}

#[test]
fn arming_a_replay_twice_still_replays_once() {
    // A one-shot flag. An author who clicks the button twice must not get the
    // world injected on two consecutive turns — the second injection would cost
    // tokens and read as the model insisting.
    use dio_lorebook::lorebook::LorebookStore;
    use dio_store::SqliteCharacterMemoryRepository;

    let db = store();
    let session = "UI-REPLAY";
    let sid = dio_core::session::SessionId::new(session);
    arm_replay(&db, &sid).expect("first arm");
    arm_replay(&db, &sid).expect("second arm");

    let repo = SqliteCharacterMemoryRepository::open(&db).expect("store");
    // The world page arms the session-wide row, so this asks for it by the
    // reserved value rather than for some character — that fallback is the
    // thing being tested, not an incidental detail of the call.
    let all = dio_lorebook::lorebook::REPLAY_ALL;
    assert_eq!(
        repo.take_lore_replay(&sid, all).expect("take"),
        Some(None),
        "an armed replay is pending, with no payload — replay the world itself"
    );
    assert_eq!(
        repo.take_lore_replay(&sid, all).expect("take again"),
        None,
        "one arm means one replay, however many times it was clicked"
    );
}
