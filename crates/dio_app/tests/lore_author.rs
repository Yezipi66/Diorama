//! `diorama lore` — the author's side of the world.
//!
//! # This is the entrance the module was missing
//!
//! Until now `write_lorebook` had **no production caller**: the lorebook could
//! be created by a Rust test and by nothing else. The plan puts the author in
//! charge — "first version Lorebook is read-only, user manually edits" — and this is that "manually".
//!
//! # Why the command takes no owner
//!
//! The plan says permissions must be derived server-side and never taken from
//! client input. It also says the first lorebook is read-only and the user edits
//! it by hand. Those two together mean there is no owner field to check: the
//! person running the CLI holds the file, and the characters inside it are not
//! authors. The mechanism that *does* need a check is the marker rebinding in
//! `chat_tools`, where a model could forge a marker — and no model can reach
//! this command.
//!
//! So a `lore set --owner` flag would be worse than absent: it would suggest a
//! permission boundary that is not there. `LoreArgs` parses it as an unknown
//! option instead, loudly.

use dio_app::dispatch;
use dio_core::session::SessionId;
use dio_lorebook::lorebook::LorebookStore;
use dio_store::SqliteCharacterMemoryRepository;

struct Fixture {
    _dir: tempfile::TempDir,
    db: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = dir.path().join("story.db");
    // Touch the store so the schema exists before a command reads it.
    SqliteCharacterMemoryRepository::open(&db).expect("store");
    Fixture {
        _dir: dir,
        db: db.display().to_string(),
    }
}

fn run(f: &Fixture, args: &[&str]) -> Result<String, String> {
    let mut argv: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    argv.push("--store".to_owned());
    argv.push(f.db.clone());
    dispatch(&argv).map_err(|e| e.to_string())
}

const FIRST: &str = "钟楼敲十三下表示宵禁。蜀汉的北伐已经拖过第三个冬天。";

#[test]
fn an_author_can_write_a_world() {
    let f = fixture();
    let out =
        run(&f, &["lore", "set", "--text", FIRST, "--reason", "初稿"]).expect("lore set runs");
    assert!(
        out.contains("1") || out.contains("版本"),
        "it should say a version was written: {out}"
    );

    // And it is really there, read back through the store rather than the output.
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let world = repo
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("readable");
    assert_eq!(world.entries().next().unwrap().content, FIRST);
    // The version lives on `LoreRevision`, not on `Lorebook` — the world itself
    // carries no number, because a rollback that rewound the world would then
    // have to invent one. The chain is the only place a version is written down.
    //
    // Version 0, not 1. The first draft was expected to be 1 and the test caught
    // it; the code is right and the expectation was wrong. `card_revisions` starts
    // at 0 too, and the lorebook copied that deliberately — one convention across
    // both chains is worth more than an intuitive start, because "which number is
    // the first one" is a thing a reader of a `--to` flag has to be able to look up
    // in exactly one place.
    let revisions = repo
        .load_lore_revisions(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("revisions");
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].version, 0, "the chain starts at 0");
    assert_eq!(revisions[0].parent, None, "the first version has no parent");
}

#[test]
fn a_second_write_appends_a_version_rather_than_replacing() {
    // The plan asks for a version chain with a diff, so an author can see what
    // the world used to say. Overwriting in place would make that impossible and
    // would lose a rule nobody thought to copy down.
    let f = fixture();
    run(&f, &["lore", "set", "--text", FIRST, "--reason", "初稿"]).expect("first");
    run(
        &f,
        &[
            "lore",
            "set",
            "--text",
            "钟楼敲十二下表示宵禁。",
            "--reason",
            "改规则",
        ],
    )
    .expect("second");

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let world = repo
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("readable");
    assert!(
        world.entries().next().unwrap().content.contains("十二下"),
        "the newer text wins"
    );

    let revisions = repo
        .load_lore_revisions(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("revisions");
    assert_eq!(revisions.len(), 2, "both versions are kept");
    assert!(revisions
        .iter()
        .any(|r| r.lore.entries().next().unwrap().content.contains("十三下")));
}

#[test]
fn the_versions_can_be_listed() {
    let f = fixture();
    run(&f, &["lore", "set", "--text", FIRST, "--reason", "初稿"]).expect("first");
    run(
        &f,
        &[
            "lore",
            "set",
            "--text",
            "改过的世界。",
            "--reason",
            "第二次",
        ],
    )
    .expect("second");

    let out = run(&f, &["lore", "log"]).expect("lore log runs");
    assert!(
        out.contains("初稿"),
        "the reasons are the point of a log: {out}"
    );
    assert!(out.contains("第二次"));
}

#[test]
fn a_world_can_be_rolled_back_to_an_earlier_version() {
    // Plan acceptance: "Lorebook revision is rollbackable". Rollback appends rather than
    // deletes — the version that was current becomes history, so a rollback is
    // itself undoable.
    let f = fixture();
    run(&f, &["lore", "set", "--text", FIRST, "--reason", "初稿"]).expect("first");
    run(
        &f,
        &[
            "lore",
            "set",
            "--text",
            "错得离谱的世界。",
            "--reason",
            "手滑",
        ],
    )
    .expect("second");

    // `--to 0`, not `--to 1`. The first draft of this test asked for 1 and the
    // assertion failed — correctly. Version 1 *is* the mistaken one, so `--to 1`
    // was a no-op that looked like a success, and it restored the wrong text
    // without any error. That is exactly the failure mode the plan warns about:
    // "a rollback that guessed would answer 'restore the world as authored' with
    // a blank world."
    let out = run(&f, &["lore", "revert", "--to", "0"]).expect("revert runs");
    assert!(
        out.contains("0") || out.contains("回退"),
        "reports what it did: {out}"
    );

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    let world = repo
        .read_lorebook(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("readable");
    let restored = world.entries().next().unwrap().content.clone();
    assert!(
        restored.contains("十三下"),
        "the world should be back to version 1's text: {restored}"
    );
    // Appended, not rewound: three versions now, and version 2 is still readable.
    let revisions = repo
        .load_lore_revisions(&SessionId::new(dio_app::DEFAULT_SESSION))
        .expect("revisions");
    assert_eq!(revisions.len(), 3, "a rollback appends, it does not rewind");
    assert_eq!(
        revisions[2].version, 2,
        "the revert is the third entry, numbered 2"
    );
    assert!(
        revisions[1]
            .lore
            .entries()
            .next()
            .unwrap()
            .content
            .contains("错得离谱"),
        "the mistaken version is still readable — a rollback is undoable"
    );
}

#[test]
fn reverting_to_a_version_that_does_not_exist_is_refused() {
    // Not an error to swallow. A rollback that guessed would answer "restore the
    // world as authored" with a blank world, and the author would have no way to
    // tell that from having authored a blank world.
    let f = fixture();
    run(&f, &["lore", "set", "--text", FIRST, "--reason", "初稿"]).expect("first");
    let err = run(&f, &["lore", "revert", "--to", "7"]).expect_err("must refuse");
    assert!(
        err.to_lowercase().contains("7") || err.contains("不存在"),
        "the error should name the version it could not find: {err}"
    );

    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    assert_eq!(
        repo.load_lore_revisions(&SessionId::new(dio_app::DEFAULT_SESSION))
            .expect("revisions")
            .len(),
        1,
        "a refused revert must not have written anything"
    );
}

#[test]
fn a_blank_world_is_refused() {
    // A world with no rules is not a world, and an empty scope would render as
    // though the author had written nothing on purpose.
    let f = fixture();
    run(&f, &["lore", "set", "--text", "初稿", "--reason", "x"]).expect("first");
    let err = run(&f, &["lore", "set", "--text", "   ", "--reason", "空"]).expect_err("refused");
    assert!(
        err.contains("--text") || err.contains("空"),
        "the error should point at the text: {err}"
    );
}

#[test]
fn lore_refuses_an_owner_flag() {
    // There is no permission boundary on this command, so accepting `--owner`
    // would advertise one that does not exist. Refusing it loudly is the honest
    // shape, and this test is what stops a future author from "helpfully"
    // adding the flag.
    let f = fixture();
    let err = run(
        &f,
        &[
            "lore", "set", "--text", FIRST, "--reason", "x", "--owner", "someone",
        ],
    )
    .expect_err("no owner flag");
    assert!(
        err.contains("owner"),
        "the error should name the flag: {err}"
    );
}
