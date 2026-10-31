//! Loading a cast off the disk.
//!
//! The interesting cases here are the ones a per-file check cannot reach.
//! Whether one well-formed card parses is already settled in `dio_core`; what
//! is unsettled is what happens to a *directory* — which file gets blamed when
//! one of them is wrong, what happens when two of them disagree about who they
//! are, and whether the answer is the same twice in a row.

use std::path::Path;

use dio_app::cards::{load_card, CardLibrary, CardLoadError};
use dio_core::character_card::CARD_SCHEMA_VERSION;
use dio_core::placeholder::expand;
use dio_core::session::CharacterId;

/// A minimal but complete card. Only the id and the name vary between fixtures.
fn card_json(id: &str, name: &str) -> String {
    format!(
        r#"{{
  "schema_version": "v0",
  "character_id": "{id}",
  "core": {{
    "name": "{name}",
    "species": "human",
    "core_identity": "Someone."
  }}
}}"#
    )
}

fn write(dir: &Path, file: &str, body: &str) {
    std::fs::write(dir.join(file), body).expect("fixture must be writable");
}

fn dir_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for (file, body) in files {
        write(dir.path(), file, body);
    }
    dir
}

#[test]
fn a_directory_of_cards_loads_keyed_by_id() {
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("lu_chi.json", &card_json("char_00000003", "陆迟")),
    ]);

    let library = CardLibrary::load_dir(dir.path()).expect("both cards are valid");

    assert_eq!(library.len(), 2);
    let su_wan = library
        .get(&CharacterId::new("char_00000002"))
        .expect("looked up by id, not by file name");
    assert_eq!(su_wan.card.core.name, "苏晚");
    // The path survives loading: a card cannot say which file it came from.
    assert!(su_wan.path.ends_with("su_wan.json"), "{:?}", su_wan.path);
}

#[test]
fn two_cards_claiming_one_id_are_refused() {
    // The failure no per-file validation can see: each card is individually
    // perfect. `character_id` is the memory-scope key, so accepting both would
    // hand two characters one shared past.
    let dir = dir_with(&[
        ("a.json", &card_json("char_00000002", "苏晚")),
        ("b.json", &card_json("char_00000002", "另一个人")),
    ]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a shared id must not load");

    match err {
        CardLoadError::DuplicateId { id, first, second } => {
            assert_eq!(id.as_str(), "char_00000002");
            // Both files are named: being told there is a duplicate without
            // being told where is not actionable.
            assert!(first.ends_with("a.json"), "{first:?}");
            assert!(second.ends_with("b.json"), "{second:?}");
        }
        other => panic!("expected DuplicateId, got {other}"),
    }
}

#[test]
fn which_file_is_blamed_for_a_duplicate_does_not_depend_on_the_filesystem() {
    // `read_dir` order is not specified. Without the sort, "first" and "second"
    // could swap between machines, and a report that moves is one nobody
    // trusts.
    let dir = dir_with(&[
        ("z_last.json", &card_json("char_00000002", "Z")),
        ("a_first.json", &card_json("char_00000002", "A")),
    ]);

    for _ in 0..5 {
        match CardLibrary::load_dir(dir.path()).expect_err("still a duplicate") {
            CardLoadError::DuplicateId { first, second, .. } => {
                assert!(first.ends_with("a_first.json"), "{first:?}");
                assert!(second.ends_with("z_last.json"), "{second:?}");
            }
            other => panic!("expected DuplicateId, got {other}"),
        }
    }
}

#[test]
fn a_pre_spec_id_is_rejected_and_the_file_is_named() {
    // The id gate lives in the type, so the loader does not re-check it. What
    // the loader adds is *which file* — serde alone reports a line and a column
    // in a document whose name it never knew.
    let dir = dir_with(&[
        ("good.json", &card_json("char_00000002", "苏晚")),
        ("stale.json", &card_json("CH-SUWAN", "苏晚")),
    ]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a pre-spec id must not load");

    match err {
        CardLoadError::Malformed { path, cause } => {
            assert!(path.ends_with("stale.json"), "{path:?}");
            assert!(cause.contains("CH-SUWAN"), "{cause}");
        }
        other => panic!("expected Malformed, got {other}"),
    }
}

#[test]
fn malformed_json_names_the_file_and_the_position() {
    let dir = dir_with(&[("broken.json", "{ \"schema_version\": ")]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("truncated json must not load");

    match err {
        CardLoadError::Malformed { path, cause } => {
            assert!(path.ends_with("broken.json"), "{path:?}");
            assert!(cause.contains("line"), "position must survive: {cause}");
        }
        other => panic!("expected Malformed, got {other}"),
    }
}

#[test]
fn non_json_neighbours_are_ignored_not_rejected() {
    // A card directory is a place humans edit, so it accumulates debris. None
    // of it should be able to stop the cast from loading.
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("README.md", "cards live here"),
        ("su_wan.json.bak", "{ this is not json at all"),
    ]);

    let library = CardLibrary::load_dir(dir.path()).expect("debris must not break loading");
    assert_eq!(library.len(), 1);
}

#[test]
fn a_subdirectory_is_not_descended_into() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        dir.path(),
        "su_wan.json",
        &card_json("char_00000002", "苏晚"),
    );
    let backup = dir.path().join("backup");
    std::fs::create_dir(&backup).expect("mkdir");
    // Same id as the live card: were the loader recursive, this backup would
    // turn a working directory into a duplicate-id failure.
    std::fs::write(
        backup.join("su_wan.json"),
        card_json("char_00000002", "苏晚"),
    )
    .expect("write");

    let library = CardLibrary::load_dir(dir.path()).expect("the backup is not part of the cast");
    assert_eq!(library.len(), 1);
}

#[test]
fn an_empty_directory_is_a_cast_of_nobody_not_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let library = CardLibrary::load_dir(dir.path()).expect("no cards yet is a real state");
    assert!(library.is_empty());
}

#[test]
fn a_missing_directory_is_reported_by_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("nowhere");

    match CardLibrary::load_dir(&missing).expect_err("cannot load what is not there") {
        CardLoadError::DirectoryUnreadable { path, .. } => assert_eq!(path, missing),
        other => panic!("expected DirectoryUnreadable, got {other}"),
    }
}

#[test]
fn a_missing_file_is_reported_by_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("gone.json");

    match load_card(&missing).expect_err("cannot load what is not there") {
        CardLoadError::Unreadable { path, .. } => assert_eq!(path, missing),
        other => panic!("expected Unreadable, got {other}"),
    }
}

#[test]
fn the_listing_is_ordered_by_id_not_by_file_name() {
    // Sorted output is what makes two runs diffable; file names are the
    // author's business and change for reasons that are not the cast's.
    let dir = dir_with(&[
        ("aaa.json", &card_json("char_00000003", "陆迟")),
        ("zzz.json", &card_json("char_00000002", "苏晚")),
    ]);

    let library = CardLibrary::load_dir(dir.path()).expect("valid");
    let listing = dio_app::cards::render(&library);
    let su_wan = listing.find("char_00000002").expect("su wan is listed");
    let lu_chi = listing.find("char_00000003").expect("lu chi is listed");
    assert!(su_wan < lu_chi, "listing must be ordered by id:\n{listing}");
    assert!(listing.contains("苏晚"), "{listing}");
    assert!(listing.contains("zzz.json"), "{listing}");
}

#[test]
fn the_cards_command_reaches_the_loader() {
    // Reachability check: a loader nothing can call is a loader nobody can find
    // out is broken.
    let dir = dir_with(&[("su_wan.json", &card_json("char_00000002", "苏晚"))]);
    let args = vec![
        "cards".to_string(),
        dir.path().to_string_lossy().into_owned(),
    ];

    let out = dio_app::dispatch(&args).expect("the command must reach the loader");
    assert!(out.contains("char_00000002"), "{out}");
    assert!(out.contains("苏晚"), "{out}");
}

#[test]
fn the_cards_command_needs_a_directory() {
    let err = dio_app::dispatch(&["cards".to_string()]).expect_err("no default cast location");
    assert!(err.to_string().contains("cards"), "{err}");
}

#[test]
fn a_load_failure_surfaces_through_the_command() {
    let dir = dir_with(&[
        ("a.json", &card_json("char_00000002", "苏晚")),
        ("b.json", &card_json("char_00000002", "另一个人")),
    ]);
    let args = vec![
        "cards".to_string(),
        dir.path().to_string_lossy().into_owned(),
    ];

    let err = dio_app::dispatch(&args).expect_err("a duplicate must not be printed as success");
    assert!(err.to_string().contains("char_00000002"), "{err}");
    assert!(err.to_string().contains("two cards"), "{err}");
}

// ---------------------------------------------------------------------------
// Handing out the next number
// ---------------------------------------------------------------------------
//
// One property carries this whole section: what is on disk now must not be
// what decides the next id. Every test below is a way of making the two
// disagree and checking which one wins.

use dio_app::cards::{create_card, mint_character_id, MintError, SEQ_FILE};

#[test]
fn a_directory_nobody_has_used_starts_at_one() {
    let dir = dir_with(&[]);
    let id = mint_character_id(dir.path()).expect("a fresh directory can be numbered");
    assert_eq!(id.as_str(), "char_00000001");
}

#[test]
fn the_counter_is_written_down_before_the_id_is_returned() {
    // A number issued but not recorded is a number that gets issued twice.
    let dir = dir_with(&[]);
    let id = mint_character_id(dir.path()).expect("mint");
    let recorded: u64 = std::fs::read_to_string(dir.path().join(SEQ_FILE))
        .expect("the counter must exist by the time the caller has the id")
        .trim()
        .parse()
        .expect("a decimal number");
    assert_eq!(recorded, id.seq());
}

#[test]
fn no_id_is_ever_issued_twice() {
    let dir = dir_with(&[]);
    let issued: Vec<_> = (0..5)
        .map(|_| mint_character_id(dir.path()).expect("mint"))
        .collect();
    let mut unique = issued.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), issued.len(), "{issued:?}");
}

#[test]
fn deleting_the_newest_character_does_not_free_their_number() {
    // The reason the counter is a file instead of a `max(id) + 1`. Recycling a
    // dead character's id hands a stranger their memory scope, and it happens
    // silently: every card in the directory is individually perfect.
    let dir = dir_with(&[]);
    let first = create_card(dir.path(), "苏晚", "human", "Someone.").expect("first");
    let second = create_card(dir.path(), "陆迟", "human", "Someone.").expect("second");
    std::fs::remove_file(&second.path).expect("hard-delete the newest card");

    let third = mint_character_id(dir.path()).expect("mint after a deletion");
    assert_ne!(
        third, second.card.character_id,
        "a deleted character's id came back"
    );
    assert_ne!(third, first.card.character_id);
    assert_eq!(third.seq(), 3);
}

#[test]
fn a_directory_with_cards_but_no_counter_is_refused() {
    let dir = dir_with(&[("su_wan.json", &card_json("char_00000002", "苏晚"))]);
    let error = mint_character_id(dir.path()).unwrap_err();
    assert!(
        matches!(error, MintError::WatermarkMissing { cards: 1, .. }),
        "{error:?}"
    );
    // Refusing is only useful if it also says how to proceed, since the one
    // thing it will not do is guess.
    assert!(error.to_string().contains(SEQ_FILE), "{error}");
}

#[test]
fn a_counter_that_has_gone_backwards_is_caught_by_the_cards() {
    // Restoring the counter from an older copy would otherwise re-issue ids
    // that are currently in use.
    let dir = dir_with(&[("su_wan.json", &card_json("char_00000101", "苏晚"))]);
    write(dir.path(), SEQ_FILE, "7\n");
    match mint_character_id(dir.path()).unwrap_err() {
        MintError::WatermarkBehind { watermark, seq, .. } => {
            assert_eq!(watermark, 7);
            assert_eq!(seq, 1025);
        }
        other => panic!("expected the counter to be disproved, got {other:?}"),
    }
}

#[test]
fn a_counter_ahead_of_the_cast_is_not_an_error() {
    // Gaps are normal: numbers are burned, never reclaimed, so a missing id is
    // not evidence that anything is wrong.
    let dir = dir_with(&[("su_wan.json", &card_json("char_00000002", "苏晚"))]);
    write(dir.path(), SEQ_FILE, "900\n");
    assert_eq!(mint_character_id(dir.path()).expect("mint").seq(), 901);
}

#[test]
fn a_damaged_counter_is_not_read_as_zero() {
    // Zero would re-issue the entire cast from the beginning.
    let dir = dir_with(&[]);
    write(dir.path(), SEQ_FILE, "eleven\n");
    let error = mint_character_id(dir.path()).unwrap_err();
    assert!(
        matches!(error, MintError::WatermarkMalformed { .. }),
        "{error:?}"
    );
}

#[test]
fn the_counter_is_not_mistaken_for_a_card() {
    let dir = dir_with(&[]);
    create_card(dir.path(), "苏晚", "human", "Someone.").expect("create");
    let library = CardLibrary::load_dir(dir.path()).expect("bookkeeping is not a character");
    assert_eq!(library.len(), 1);
}

#[test]
fn a_written_card_reads_back_as_itself() {
    let dir = dir_with(&[]);
    let made = create_card(dir.path(), "苏晚", "human", "住在东京。").expect("create");
    let read_back =
        load_card(&made.path).expect("what this module writes, it must be able to read");
    assert_eq!(read_back, made.card);
    assert_eq!(read_back.core.name, "苏晚");
}

#[test]
fn a_card_file_carries_no_identity_of_its_own() {
    let dir = dir_with(&[]);
    let made = create_card(dir.path(), "苏晚", "human", "Someone.").expect("create");
    let text = std::fs::read_to_string(&made.path).expect("the card is readable");
    assert!(
        !text.contains("\"character_id\""),
        "the authoring file must not carry its id — the file name is the id:\n{text}"
    );
    // ...and the loader puts the identity back from the file name.
    let read_back = load_card(&made.path).expect("load");
    assert_eq!(
        read_back.character_id, made.card.character_id,
        "loading must re-attach the id the file name carries"
    );
}

#[test]
fn a_new_card_is_filed_under_its_id() {
    let dir = dir_with(&[]);
    let made = create_card(dir.path(), "苏晚", "human", "Someone.").expect("create");
    assert!(
        made.path.ends_with("char_00000001.json"),
        "two characters with one name must not fight over a filename: {:?}",
        made.path
    );
}

#[test]
fn a_new_card_never_lands_on_an_id_that_is_already_there() {
    let dir = dir_with(&[("su_wan.json", &card_json("char_00000002", "苏晚"))]);
    write(dir.path(), SEQ_FILE, "2\n");
    let made = create_card(dir.path(), "陆迟", "human", "Someone.").expect("create");
    assert_eq!(made.card.character_id.seq(), 3);
    let library = CardLibrary::load_dir(dir.path()).expect("no duplicate id");
    assert_eq!(library.len(), 2);
}

#[test]
fn cards_new_is_reachable_from_the_command_line() {
    // Same reachability check the listing half gets: a use case that only the
    // library can run is not a use case yet.
    let dir = dir_with(&[]);
    let out = dio_app::dispatch(&cli(&[
        "cards",
        "new",
        &dir.path().display().to_string(),
        "--name",
        "苏晚",
        "--species",
        "human",
        "--identity",
        "Someone.",
    ]))
    .expect("cards new");
    assert!(out.contains("char_00000001"), "{out}");
    assert!(out.contains("苏晚"), "{out}");
}

#[test]
fn cards_new_will_not_invent_the_parts_it_was_not_told() {
    let dir = dir_with(&[]);
    let err = dio_app::dispatch(&cli(&[
        "cards",
        "new",
        &dir.path().display().to_string(),
        "--name",
        "苏晚",
    ]))
    .unwrap_err();
    assert!(err.to_string().contains("--species"), "{err}");
    // And it failed before minting, so a mistyped command costs no id.
    assert!(
        !dir.path().join(SEQ_FILE).exists(),
        "the counter moved on a command that never created anything"
    );
}

fn cli(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

// ---------------------------------------------------------------------------
// A cast on disk is what a stored memory is read through
// ---------------------------------------------------------------------------
//
// `dio_core` proves the reader against a cast built from literals. What that
// cannot prove is that the *real* cast — a directory of JSON — is a usable
// source of names, and that a card which is simply not there behaves the way
// removing a character is supposed to behave.

#[test]
fn a_stored_body_reads_as_names_through_a_loaded_cast() {
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("lu_chi.json", &card_json("char_00000003", "陆迟")),
        ("traveller.json", &card_json("user_00000001", "旅人")),
    ]);
    let library = CardLibrary::load_dir(dir.path()).expect("valid cards");

    let stored =
        "{{char_00000003:陆迟}}看到{{char_00000002:苏晚}}在{{user_00000001:旅人}}面前弹了一首歌。";
    assert_eq!(
        expand(stored, &library).unwrap(),
        "陆迟看到苏晚在旅人面前弹了一首歌。"
    );
}

#[test]
fn a_torn_up_card_costs_a_name_and_not_the_memory() {
    // 苏晚's card is gone. This memory is 陆迟's, and 陆迟 is still here: the
    // sentence has to keep working, because the deletion was a decision about
    // a different character.
    //
    // The name 苏晚 is not lost with the card: it was written into the body
    // beside the id, and that is exactly what the reference form is for. A
    // body that carried only an id would have had nothing left to say.
    let dir = dir_with(&[
        ("lu_chi.json", &card_json("char_00000003", "陆迟")),
        ("traveller.json", &card_json("user_00000001", "旅人")),
    ]);
    let library = CardLibrary::load_dir(dir.path()).expect("valid cards");

    let stored =
        "{{char_00000003:陆迟}}看到{{char_00000002:苏晚}}在{{user_00000001:旅人}}面前弹了一首歌。";
    let out = expand(stored, &library).unwrap();

    assert_eq!(out, "陆迟看到苏晚在旅人面前弹了一首歌。");
    // Nothing from the machinery reached the story.
    assert!(!out.contains('{'), "{out}");
    assert!(!out.contains("char_"), "{out}");
}

#[test]
fn renaming_a_character_rewrites_no_stored_byte() {
    // The whole reason bodies store identities. Same stored string, different
    // card on disk, different rendering.
    let stored = "{{user_00000001:旅人}}弹了一首歌。";

    let before = dir_with(&[("u.json", &card_json("user_00000001", "旅人"))]);
    let after = dir_with(&[("u.json", &card_json("user_00000001", "阿澈"))]);

    let before = CardLibrary::load_dir(before.path()).expect("valid card");
    let after = CardLibrary::load_dir(after.path()).expect("valid card");

    assert_eq!(expand(stored, &before).unwrap(), "旅人弹了一首歌。");
    assert_eq!(expand(stored, &after).unwrap(), "阿澈弹了一首歌。");
}

// ---------------------------------------------------------------------------
// Schema migration on the way in
// ---------------------------------------------------------------------------

/// A card as it was written before v1: no `long_term_goals`, and a version that
/// says so. Written out in full rather than derived from [`card_json`] because
/// the point is that a *field is missing* — a helper that always emits the
/// current shape could not produce one.
const V0_CARD: &str = r#"{
  "schema_version": "v0",
  "character_id": "char_00000002",
  "core": {
    "name": "苏晚",
    "species": "人类",
    "core_identity": "在老城区开夜班便利店的店长。",
    "core_personality": ["温和"],
    "core_principles": ["答应过的事一定做到"],
    "role_anchors": ["便利店店长"]
  }
}"#;

#[test]
fn a_card_written_before_the_current_version_loads() {
    // The whole reason a migration exists: somebody's card directory is full of
    // files this build did not write, and upgrading the software must not cost
    // them their cast.
    let dir = dir_with(&[("su_wan.json", V0_CARD)]);

    let library = CardLibrary::load_dir(dir.path()).expect("an older card still loads");
    let card = &library
        .get(&CharacterId::new("char_00000002"))
        .expect("by id")
        .card;

    assert_eq!(card.core.name, "苏晚");
    assert_eq!(card.core.core_personality, vec!["温和"]);
    // Brought forward, and the field the newer version added is there.
    assert_eq!(card.schema_version, CARD_SCHEMA_VERSION);
    assert!(
        card.core.long_term_goals.is_empty(),
        "a field the author never wrote defaults empty, and is not invented"
    );
}

#[test]
fn a_card_from_a_newer_version_names_the_file_and_the_versions() {
    // Refused, not half-read. A character whose card is a shape this build does
    // not understand is a character whose card would be silently missing a
    // field, and the reader would have no way to know.
    let future = V0_CARD.replace("\"v0\"", "\"v9\"");
    let dir = dir_with(&[("su_wan.json", &future)]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a future card must not load");

    match err {
        CardLoadError::UnsupportedSchema { path, found, cause } => {
            assert!(path.ends_with("su_wan.json"), "{path:?}");
            assert_eq!(found, "v9");
            assert!(cause.contains('9'), "the cause names it: {cause}");
            assert!(
                cause.contains(CARD_SCHEMA_VERSION),
                "the cause names what this build reads: {cause}"
            );
        }
        other => panic!("expected UnsupportedSchema, got {other}"),
    }
}

#[test]
fn a_card_whose_version_is_not_a_version_is_refused_and_the_file_is_named() {
    let typo = V0_CARD.replace("\"v0\"", "\"banana\"");
    let dir = dir_with(&[("su_wan.json", &typo)]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a typo is not a version");

    match err {
        CardLoadError::UnsupportedSchema { path, found, cause } => {
            assert!(path.ends_with("su_wan.json"), "{path:?}");
            assert_eq!(found, "banana");
            assert!(cause.contains("banana"), "{cause}");
        }
        other => panic!("expected UnsupportedSchema, got {other}"),
    }
}

#[test]
fn an_older_card_and_a_current_one_coexist_in_one_directory() {
    // A cast is edited by hand over months, so a directory holding two schema
    // versions is the normal state during an upgrade, not a broken one.
    let current = card_json("char_00000003", "陆迟");
    let dir = dir_with(&[("su_wan.json", V0_CARD), ("lu_chi.json", &current)]);

    let library = CardLibrary::load_dir(dir.path()).expect("both are loadable");
    assert_eq!(library.len(), 2);
    for loaded in library.iter() {
        assert_eq!(loaded.card.schema_version, CARD_SCHEMA_VERSION);
    }
}

#[test]
fn loading_an_older_card_does_not_rewrite_the_authors_file() {
    // The authoring file is what a person wrote. A migration is applied in
    // memory; rewriting the file would make a read into an edit, and there
    // would be no way back to the version they wrote.
    let dir = dir_with(&[("su_wan.json", V0_CARD)]);
    let path = dir.path().join("su_wan.json");
    let before = std::fs::read_to_string(&path).expect("read");

    CardLibrary::load_dir(dir.path()).expect("loads");

    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        before,
        "loading a card must not edit it"
    );
}

// ---------------------------------------------------------------------------
// A card with no name is refused
// ---------------------------------------------------------------------------

/// A card whose `core.name` is blank — the shape a hand-edited file takes
/// when somebody clears the field and saves.
///
/// Written as a full document rather than derived from [`card_json`],
/// because the point is the *value*, not the shape of the file.
fn nameless_card_json(id: &str) -> String {
    format!(
        r#"{{
  "schema_version": "v0",
  "character_id": "{id}",
  "core": {{
    "name": "  ",
    "species": "human",
    "core_identity": "Someone."
  }}
}}"#
    )
}

#[test]
fn a_card_with_a_blank_name_is_refused_and_the_file_is_named() {
    // The interface already refuses an empty name on the way in. This is the
    // other way in: a file somebody edited by hand. The refusal has to name
    // the file, because "a card has no name" is not actionable on its own.
    let dir = dir_with(&[("ghost.json", &nameless_card_json("char_00000009"))]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a nameless card must not load");

    match err {
        CardLoadError::Nameless { path, id } => {
            assert!(path.ends_with("ghost.json"), "{path:?}");
            assert_eq!(id.as_str(), "char_00000009");
        }
        other => panic!("expected Nameless, got {other}"),
    }
}

#[test]
fn the_refusal_says_which_file_has_no_name() {
    // "A card has no name" is not actionable. "This file has no name, and
    // here is the file" is.
    let dir = dir_with(&[("ghost.json", &nameless_card_json("char_00000009"))]);

    let err = CardLibrary::load_dir(dir.path()).expect_err("a nameless card must not load");
    let text = err.to_string();
    assert!(text.contains("ghost.json"), "{text}");
    assert!(text.contains("char_00000009"), "{text}");
}

#[test]
fn one_nameless_card_stops_the_whole_directory() {
    // The owner's choice: a cast is one thing, and a cast missing a name is
    // not the cast its author believes they wrote. A directory that loaded
    // with one character quietly missing would be a cast the author cannot
    // see the shape of.
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("ghost.json", &nameless_card_json("char_00000009")),
    ]);

    CardLibrary::load_dir(dir.path()).expect_err("a nameless card stops the directory");
}

#[test]
fn a_cast_of_named_cards_loads_as_before() {
    // The refusal must not cost the normal case.
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("traveller.json", &card_json("user_00000001", "旅人")),
    ]);

    let library = CardLibrary::load_dir(dir.path()).expect("valid cards");
    assert_eq!(library.len(), 2);
}

#[test]
fn a_card_written_with_no_name_is_refused_before_it_burns_a_number() {
    // The write side has to agree with the read side, or this crate would
    // write a card it then refuses to read — and it would have burned a
    // number out of the one counter the cast and the persona share.
    let dir = dir_with(&[]);

    let err = dio_app::cards::create_card(dir.path(), "   ", "human", "Someone.")
        .expect_err("a nameless card must not be written");
    assert!(
        matches!(err, dio_app::cards::MintError::Nameless),
        "{err:?}"
    );
    // Nothing was written.
    assert_eq!(
        std::fs::read_dir(dir.path()).expect("read dir").count(),
        0,
        "a refused card must leave no file behind"
    );
}

// ---------------------------------------------------------------------------
// The cast this world may name
// ---------------------------------------------------------------------------

/// Four cards on disk: three cast members and one persona.
fn a_library_of_four() -> (tempfile::TempDir, CardLibrary) {
    let dir = dir_with(&[
        ("su_wan.json", &card_json("char_00000002", "苏晚")),
        ("lu_chi.json", &card_json("char_00000003", "陆迟")),
        ("shen_yuan.json", &card_json("char_00000004", "沈远")),
        ("traveller.json", &card_json("user_00000001", "旅人")),
    ]);
    let library = CardLibrary::load_dir(dir.path()).expect("valid cards");
    (dir, library)
}

#[test]
fn the_cast_holds_this_worlds_roster_and_the_player_and_nobody_else() {
    // The bug this replaces: the cast was the whole card directory, so a
    // system prompt carried a map of every character anybody ever wrote
    // down. The rule is that the model only knows the people in this world
    // — and the player, who is in every conversation without being in
    // `character_states`.
    let (_dir, library) = a_library_of_four();

    // One character is in this world. The other two are on disk and are not
    // in it.
    let roster = vec![CharacterId::new("char_00000002")];
    let user = CharacterId::new("user_00000001");

    let names = library.world_names(&roster, &user);

    assert_eq!(
        names.get(&CharacterId::new("char_00000002")),
        Some("苏晚"),
        "the roster member is in the cast"
    );
    assert_eq!(
        names.get(&CharacterId::new("user_00000001")),
        Some("旅人"),
        "the player is in the cast"
    );
    assert_eq!(
        names.get(&CharacterId::new("char_00000003")),
        None,
        "a character who is not in this world is not in the cast"
    );
    assert_eq!(
        names.get(&CharacterId::new("char_00000004")),
        None,
        "a character who is not in this world is not in the cast"
    );
    assert_eq!(names.len(), 2, "two lanes, two people");
}

#[test]
fn the_cast_is_not_the_card_directory() {
    // The same fact, stated as a count: the library holds four cards and
    // the cast holds two of them.
    let (_dir, library) = a_library_of_four();
    assert_eq!(library.len(), 4);

    let names = library.world_names(
        &[CharacterId::new("char_00000002")],
        &CharacterId::new("user_00000001"),
    );
    assert_eq!(names.len(), 2);
}

#[test]
fn the_player_is_in_the_cast_even_though_the_player_has_no_state() {
    // The player is not in `character_states` — the player has no health,
    // position, interior or mood in the world; they are the narrator's
    // voice. And the player is in every conversation, so the prompt has to
    // be able to name them.
    let (_dir, library) = a_library_of_four();

    // A roster of nobody at all: the world has no characters in it.
    let names = library.world_names(&[], &CharacterId::new("user_00000001"));
    assert_eq!(names.get(&CharacterId::new("user_00000001")), Some("旅人"));
    assert_eq!(names.len(), 1);
}

#[test]
fn a_cast_member_whose_card_is_gone_has_no_name_rather_than_a_wrong_one() {
    // The card was torn up. The character is still in this world, so the
    // model may still refer to them — and the reference says they have no
    // name, which is the only thing that is true.
    let dir = dir_with(&[("traveller.json", &card_json("user_00000001", "旅人"))]);
    let library = CardLibrary::load_dir(dir.path()).expect("valid card");

    let names = library.world_names(
        &[CharacterId::new("char_00000002")],
        &CharacterId::new("user_00000001"),
    );
    assert_eq!(names.get(&CharacterId::new("char_00000002")), None);
    assert_eq!(names.get(&CharacterId::new("user_00000001")), Some("旅人"));
}

#[test]
fn a_name_the_caller_already_holds_wins_over_the_card_on_disk() {
    // The background write job carries the card of the character it writes
    // for. That card is the fresher truth about the name — the file on
    // disk may have been torn up, or renamed, since the job was made.
    let (_dir, library) = a_library_of_four();

    let names = library.world_names_with(
        &[CharacterId::new("char_00000002")],
        &CharacterId::new("user_00000001"),
        &[(
            CharacterId::new("char_00000002"),
            "苏晚（新名字）".to_owned(),
        )],
    );
    assert_eq!(
        names.get(&CharacterId::new("char_00000002")),
        Some("苏晚（新名字）")
    );
}
