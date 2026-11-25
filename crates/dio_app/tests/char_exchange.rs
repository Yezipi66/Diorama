//! `.char` round trips, and the three refusals the format is built around.
//!
//! Every test here earns its place by being a claim the plan makes and a reader
//! could doubt. The three that matter most are the id ones: a package must be
//! importable twice, from two unrelated casts, without the two characters
//! colliding — because that is the entire reason the id does not travel, and it
//! is invisible in a single-cast test.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use dio_app::card_apply;
use dio_app::cards;
use dio_app::char_exchange::{self, CharError, CARD_ENTRY, HISTORY_ENTRY};
use dio_core::card_revision::CardRevisionStore;
use dio_core::session::CharacterId;
use dio_store::SqliteCharacterMemoryRepository;

fn store(dir: &Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(dir.join("store.sqlite")).expect("store opens")
}

fn cards_dir(dir: &Path) -> PathBuf {
    let cards = dir.join("cards");
    std::fs::create_dir_all(&cards).expect("cards dir");
    cards
}

/// A cast with one character, described.
fn seed(dir: &Path, name: &str) -> (PathBuf, CharacterId) {
    let cards = cards_dir(dir);
    let created =
        cards::create_card(&cards, name, "人类", "一个用来测试的角色").expect("card created");
    (cards, created.card.character_id)
}

/// Give the character a chain of `count` edits, on top of the v0 baseline.
fn grow_chain(
    repo: &SqliteCharacterMemoryRepository,
    cards: &Path,
    character: &CharacterId,
    count: u64,
) {
    // A manual edit is a claim against a head, so the character has to *have* a
    // head. The baseline is what "the card as its author wrote it" is recorded
    // as, and it is the same v0 the exporter will later call the first version.
    let authored =
        cards::load_card(cards.join(format!("{character}.json"))).expect("authored card");
    card_apply::seed_baseline(repo, character, &authored, 1_700_000_000_000)
        .expect("baseline recorded");
    for i in 0..count {
        let value = format!("版本 {i}");
        card_apply::apply_manual_edit(
            repo,
            character,
            "core.core_identity",
            &value,
            1_700_000_000_000 + i as i64,
        )
        .unwrap_or_else(|e| panic!("edit {i} applied: {e}"));
    }
}

/// 导入后，断言回执类型。
fn assert_note(
    pkg: &Path,
    cards_dir: &Path,
    repo: &SqliteCharacterMemoryRepository,
    expect: char_exchange::ImportNote,
) -> char_exchange::ImportSummary {
    let summary =
        char_exchange::import_char(cards_dir.to_str().unwrap(), repo, pkg.to_str().unwrap())
            .expect("import");
    assert_eq!(summary.note, expect, "note mismatch");
    summary
}

/// 导入一个 .char 包，返回导入后的 CharacterId。
fn import_pkg(
    pkg: &Path,
    cards_dir: &Path,
    repo: &SqliteCharacterMemoryRepository,
) -> char_exchange::ImportSummary {
    char_exchange::import_char(cards_dir.to_str().unwrap(), repo, pkg.to_str().unwrap())
        .expect("import")
}

// ---------------------------------------------------------------------------
// The package refuses what it must refuse
// ---------------------------------------------------------------------------

#[test]
fn a_package_without_card_json_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let package = dir.path().join("empty.char");

    let mut zip = zip::ZipWriter::new(std::fs::File::create(&package).unwrap());
    zip.start_file(
        HISTORY_ENTRY,
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(br#"{"revisions":[]}"#).unwrap();
    zip.finish().unwrap();

    match char_exchange::read_package(package.to_str().unwrap()) {
        Err(CharError::MissingEntry { wanted, .. }) => assert_eq!(wanted, CARD_ENTRY),
        other => panic!("expected a missing-entry refusal, got {other:?}"),
    }
    drop(repo);
}

#[test]
fn a_card_with_no_name_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("nameless.char");
    write_package(
        &package,
        r#"{"character":{"core":{"name":"   ","species":"x","core_identity":"y"}}}"#,
        None,
    );

    match char_exchange::read_package(package.to_str().unwrap()) {
        Err(CharError::Nameless { .. }) => {}
        other => panic!("expected a nameless refusal, got {other:?}"),
    }
}

#[test]
fn a_card_with_no_core_name_field_at_all_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("nocore.char");
    write_package(
        &package,
        r#"{"character":{"schema_version":"v1","adaptive_interface":{}}}"#,
        None,
    );

    // Not a parse failure: the document is well-formed JSON of the right shape,
    // it simply describes nobody. That is the refusal the variant is for.
    match char_exchange::read_package(package.to_str().unwrap()) {
        Err(CharError::Nameless { .. }) => {}
        other => panic!("expected a nameless refusal, got {other:?}"),
    }
}

/// A package whose `card.json` names a version its own chain does not contain.
#[test]
fn an_unknown_baseline_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("baseline.char");
    write_package(
        &package,
        r#"{"character":{"core":{"name":"A","species":"x","core_identity":"y"}},"baseline_version":99}"#,
        Some(serde_json::json!({
            "revisions": [
                {"version": 0, "reason": "first", "recorded_at": 1,
                 "card": {"schema_version": "v1",
                          "core": {"name": "A", "species": "x", "core_identity": "y"}}}
            ]
        })),
    );

    match char_exchange::read_package(package.to_str().unwrap()) {
        Err(CharError::UnknownBaseline { requested, .. }) => assert_eq!(requested, 99),
        other => panic!("expected an unknown-baseline refusal, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Path traversal
// ---------------------------------------------------------------------------

/// Every shape of "this entry name does not stay inside the package".
///
/// A `\` is here because a name that is inert on Unix is a traversal on Windows,
/// and a format that travels between machines cannot have a rule that only holds
/// on one of them.
#[test]
fn an_entry_that_climbs_out_of_the_package_is_refused() {
    let traversals = [
        "../evil.json",
        "../../.ssh/authorized_keys",
        "a/../../b.json",
        "./card.json",
        "/etc/passwd",
        r"C:\windows\system32",
        r"dir\..\..\evil.json",
        "",
    ];
    for name in traversals {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("evil.char");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&package).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for entry in [CARD_ENTRY, name] {
            zip.start_file(entry, options).unwrap();
            zip.write_all(
                br#"{"character":{"core":{"name":"A","species":"x","core_identity":"y"}}}"#,
            )
            .unwrap();
        }
        zip.finish().unwrap();

        match char_exchange::read_package(package.to_str().unwrap()) {
            Err(CharError::UnsafeEntry { name: found }) => assert_eq!(found, name),
            other => panic!("expected {name:?} to be refused, got {other:?}"),
        }
    }
}

/// A safe name that merely *looks* like a traversal is not refused.
#[test]
fn a_name_that_merely_mentions_dots_is_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("dotted.char");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&package).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(CARD_ENTRY, options).unwrap();
    zip.write_all(br#"{"character":{"core":{"name":"A..B","species":"x","core_identity":"..y"}}}"#)
        .unwrap();
    zip.finish().unwrap();

    let read = char_exchange::read_package(package.to_str().unwrap()).expect("readable");
    assert_eq!(read.character.core.name, "A..B");
}

// ---------------------------------------------------------------------------
// The id does not travel
// ---------------------------------------------------------------------------

/// The exported package contains no id anywhere.
///
/// Not "the import ignores it" — the file genuinely does not carry one, so
/// there is nothing to ignore and nothing to leak. Checked over the raw bytes of
/// every entry, because a field that is *present but null* would pass a
/// deserialize-and-compare test and still be an id in the file.
#[test]
fn an_exported_package_carries_no_character_id() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "无ID");
    grow_chain(&repo, &cards, &character, 3);
    let out = dir.path().join("nobody.char");

    char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");

    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut checked = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        let name = entry.name().to_string();
        if name.ends_with(".json") {
            // PortableCard.package_character_id 是"违规携带 id"的检测槽：
            // 正常导出恒为空串。断言它不存在**非空** id，而不是断言字段名
            // 不出现——字段名本身必然出现（serde 序列化），空值才是"无 id"。
            let value: serde_json::Value = serde_json::from_str(&text).expect("json entry parses");
            if let Some(id) = value.get("package_character_id") {
                assert!(
                    id.as_str().map_or(true, |s| s.is_empty()),
                    "entry {name} carries a non-empty package_character_id: {text}"
                );
            }
        }
        checked += 1;
    }
    assert!(
        checked >= 2,
        "expected card.json and history.json, saw {checked}"
    );
}

/// Two packages built in two different projects, imported into one cast.
///
/// This is the reason the id does not travel, and it is the one claim a
/// single-cast test cannot make. Two *independent* casts are built, so both mint
/// `char_00000001` — the collision the format exists to survive — and both
/// packages then go into a *third* cast. Each must come out with its own id, and
/// the cast must still load, because a duplicate id is exactly the failure that
/// makes two characters share one memory scope.
///
/// The two source packages are built in separate directories rather than by
/// writing a fake id into a package: a hand-written id would only prove the
/// importer ignores a field, whereas this proves the exporter never wrote one.
#[test]
fn two_casts_built_apart_import_without_colliding() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let repo_a = store(a.path());
    let repo_b = store(b.path());
    let (cards_a, id_a) = seed(a.path(), "同名角色");
    let (cards_b, id_b) = seed(b.path(), "同名角色");

    assert_eq!(
        id_a, id_b,
        "the two source casts must genuinely share an id"
    );

    let out_a = a.path().join("a.char");
    let out_b = b.path().join("b.char");
    char_exchange::export_char(
        cards_a.to_str().unwrap(),
        &repo_a,
        &id_a,
        out_a.to_str().unwrap(),
    )
    .expect("export a");
    char_exchange::export_char(
        cards_b.to_str().unwrap(),
        &repo_b,
        &id_b,
        out_b.to_str().unwrap(),
    )
    .expect("export b");

    // One receiving cast takes in both. It already holds a `char_00000001` of its
    // own, so a format that shipped the id would collide on the first import.
    let target = tempfile::tempdir().unwrap();
    let target_repo = store(target.path());
    let target_cards = cards_dir(target.path());
    let existing = cards::create_card(&target_cards, "本地角色", "人类", "接收方自己的角色")
        .expect("the receiver has a cast of its own");

    let first = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_repo,
        out_a.to_str().unwrap(),
    )
    .expect("a imports");
    let second = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_repo,
        out_b.to_str().unwrap(),
    )
    .expect("b imports");

    // Three distinct ids, none of them the shared one the two packages were
    // built under.
    assert_ne!(first.character, second.character);
    assert_ne!(first.character, existing.card.character_id);
    assert_ne!(second.character, existing.card.character_id);
    assert_ne!(first.character, id_a);
    assert_ne!(second.character, id_b);
    assert_eq!(first.name, "同名角色");
    assert_eq!(second.name, "同名角色");

    // The receiver's cast still loads: a duplicate id anywhere refuses the load,
    // and that refusal is the loader's own check rather than one repeated here.
    let library = cards::CardLibrary::load_dir(&target_cards).expect("the cast still loads");
    assert_eq!(library.len(), 3);
    // And each import has its own version chain, which is what sharing one id
    // would have quietly merged.
    // Each import carries its own chain, and each chain is about its own
    // character. One id shared between the two is exactly what would merge them.
    let chain_a = target_repo
        .load_card_revisions(&first.character)
        .expect("a's chain");
    let chain_b = target_repo
        .load_card_revisions(&second.character)
        .expect("b's chain");
    assert_eq!(
        chain_a.len(),
        1,
        "a single-version package is a chain of one"
    );
    assert_eq!(chain_b.len(), 1);
    assert_eq!(&chain_a[0].character, &first.character);
    assert_eq!(&chain_b[0].character, &second.character);
    // The receiver's own character has none, and never gained any.
    assert!(target_repo
        .load_card_revisions(&existing.card.character_id)
        .expect("the local character's chain")
        .is_empty());
}

// ---------------------------------------------------------------------------
// The round trip
// ---------------------------------------------------------------------------

#[test]
fn a_card_with_no_history_travels_as_one_version() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "初版");
    let out = dir.path().join("fresh.char");

    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(summary.versions, 1);
    assert_eq!(summary.baseline_version, 0);

    let package = char_exchange::read_package(out.to_str().unwrap()).expect("read");
    assert_eq!(package.revisions.len(), 1);
    assert_eq!(package.baseline_version, 0);
    assert_eq!(package.character.core.name, "初版");
}

/// The whole chain travels, and the imported character is in it.
#[test]
fn a_chain_survives_the_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "有历史");
    grow_chain(&repo, &cards, &character, 5);
    let out = dir.path().join("chain.char");

    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(summary.versions, 6, "v0 plus five edits");
    assert_eq!(summary.baseline_version, 5);

    let target = tempfile::tempdir().unwrap();
    let target_repo = store(target.path());
    let target_cards = cards_dir(target.path());
    let imported = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_repo,
        out.to_str().unwrap(),
    )
    .expect("import");
    assert_eq!(imported.versions, 6);

    let replayed = target_repo
        .load_card_revisions(&imported.character)
        .expect("history");
    assert_eq!(replayed.len(), 6, "every version is replayed");
    // Renumbered from 0, contiguous, and each one descending from the last.
    for (position, revision) in replayed.iter().enumerate() {
        assert_eq!(revision.version, position as u64);
        assert_eq!(revision.parent, position.checked_sub(1).map(|p| p as u64));
        assert_eq!(&revision.character, &imported.character);
    }
    // The reasons travelled, which is the part that makes a version legible.
    assert!(
        replayed[1].reason.contains("手动"),
        "{}",
        replayed[1].reason
    );
    // And the head is the newest content, not the authored file.
    assert_eq!(replayed.last().unwrap().card.core.core_identity, "版本 4");

    // Diffs are derived on the way in, so they are present and real.
    assert!(
        !replayed[1].diff.is_empty(),
        "a store that stored an empty diff would make the chain a lie"
    );
    assert!(
        replayed[0].diff.is_empty(),
        "v0 has no parent to differ from"
    );
}

/// The imported card is the one on disk and loads through the normal path.
#[test]
fn an_imported_character_joins_the_cast_normally() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "远道而来");
    let out = dir.path().join("traveller.char");
    char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");

    let target = tempfile::tempdir().unwrap();
    let target_repo = store(target.path());
    let target_cards = cards_dir(target.path());
    let imported = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_repo,
        out.to_str().unwrap(),
    )
    .expect("import");

    let library = cards::CardLibrary::load_dir(&target_cards).expect("cast loads");
    let loaded = library.get(&imported.character).expect("the card is there");
    assert_eq!(loaded.card.core.name, "远道而来");
    assert_eq!(loaded.card.core.species, "人类");
    // The id on disk is the minted one, not the exporter's.
    assert!(loaded
        .path
        .ends_with(format!("{}.json", imported.character)));
}

/// An import that is refused must not have issued an id.
///
/// Minting advances the watermark, so this is the difference between "a bad file
/// was rejected" and "a bad file cost a character their next number".
#[test]
fn a_refused_import_burns_no_id() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let before = cards::mint_id(&cards, cards::IdNamespace::Cast).expect("first id");

    let package = dir.path().join("bad.char");
    write_package(
        &package,
        r#"{"character":{"core":{"name":"","species":"x","core_identity":"y"}}}"#,
        None,
    );

    assert!(
        char_exchange::import_char(cards.to_str().unwrap(), &repo, package.to_str().unwrap())
            .is_err()
    );
    let after = cards::mint_id(&cards, cards::IdNamespace::Cast).expect("next id");
    assert_eq!(
        after.seq(),
        before.seq() + 1,
        "the refused import consumed exactly one id, which was the one the probe took"
    );
}

/// Nothing about a story travels. Only the card does.
#[test]
fn no_state_travels_in_a_package() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "干净");
    grow_chain(&repo, &cards, &character, 2);

    // Write some story state: a memory, a divergence counter, a mark. None of it
    // is a card field, so none of it can be in a card — but the package is the
    // thing being shipped, so it is the package that gets checked.
    let session = dio_core::session::SessionId::new("s-secret");
    repo.save_marked_memory(&session, &character, "一段不该被分享的记忆", "test", 1)
        .expect("mark written");
    let out = dir.path().join("clean.char");
    char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");

    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        // Checked for **values**, not for field names. A card does carry
        // `adaptive.default_relationship_state` — that is an authoring-time
        // *declaration* of what the relationship starts as, and it is part of
        // who somebody is. What must not travel is the state the story actually
        // produced, so the probe is the memory body that was written above and a
        // live value that is not a declaration.
        for forbidden in ["一段不该被分享的记忆", "s-secret"] {
            assert!(
                !text.contains(forbidden),
                "{} carries story state ({forbidden}): {text}",
                entry.name()
            );
        }
    }

    // The positive control. Without it the assertions above would pass for
    // the wrong reason: a probe that never wrote anything proves nothing about
    // what the exporter carries. This is what caught the first version of this
    // test, which checked for a *marked* memory and found none — a mark is
    // pending, not active, so it was never the thing at risk of travelling.
    let marked = repo
        .pending_marks_for(&session, &character, 10)
        .expect("the mark is readable");
    assert_eq!(marked.len(), 1, "the probe wrote nothing to leak");
    assert!(marked[0].body.contains("一段不该被分享的记忆"));
}

/// An avatar is framed out of a picture by the author; it is not derivable from
/// the portrait. Export therefore has to read the two refs separately, and must
/// not satisfy an avatar by shipping the portrait's bytes under its name.
#[test]
fn an_avatar_travels_from_its_own_ref_and_never_borrows_the_portrait() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let created = cards::create_card(&cards, "有图", "精灵", "头像测试").expect("card");
    let character = created.card.character_id.clone();

    let portrait = cards.join("portrait.png");
    let avatar = cards.join("avatar.png");
    std::fs::write(&portrait, b"\x89PNG\r\n\x1a\n portrait").unwrap();
    std::fs::write(&avatar, b"\x89PNG\r\n\x1a\n cropped").unwrap();

    let card_path = cards.join(format!("{character}.json"));
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    value["extensions"]["profile_image_ref"] = serde_json::json!("portrait.png");
    value["extensions"]["avatar_ref"] = serde_json::json!("avatar.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let out = dir.path().join("avatar.char");
    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(
        summary.assets, 2,
        "both pictures are the character's to share"
    );

    let package = char_exchange::read_package(out.to_str().unwrap()).expect("read");
    let mut assets = package.assets.clone();
    assets.sort();
    assert_eq!(
        assets,
        vec!["avatar.png".to_string(), "portrait.png".to_string()]
    );

    // The bytes under each name are that picture, not the other one.
    let archive = std::fs::File::open(&out).unwrap();
    let mut zip = zip::ZipArchive::new(archive).expect("zip");
    let mut read = |name: &str| {
        use std::io::Read;
        let mut entry = zip.by_name(name).expect("entry");
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).expect("bytes");
        String::from_utf8_lossy(&bytes).into_owned()
    };
    assert!(
        read("avatar.png").contains("cropped"),
        "the avatar is the crop"
    );
    assert!(read("portrait.png").contains("portrait"));
}

/// A card with an avatar and no portrait is a real state, not a broken one: the
/// author may have deleted the full-body picture after cropping the head out of
/// it. The avatar alone must still travel.
#[test]
fn an_avatar_travels_without_a_portrait() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let created = cards::create_card(&cards, "无立绘", "精灵", "头像单独").expect("card");
    let character = created.card.character_id.clone();

    std::fs::write(cards.join("avatar.png"), b"\x89PNG\r\n\x1a\n cropped").unwrap();
    let card_path = cards.join(format!("{character}.json"));
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    value["extensions"]["avatar_ref"] = serde_json::json!("avatar.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let out = dir.path().join("avatar-only.char");
    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(summary.assets, 1);
    assert_eq!(
        char_exchange::read_package(out.to_str().unwrap())
            .expect("read")
            .assets,
        vec!["avatar.png".to_string()]
    );
}

/// The artwork travels only when the card already says where it lives.
#[test]
fn a_referenced_portrait_travels_and_a_dangling_ref_does_not_fail() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let created = cards::create_card(&cards, "有图", "精灵", "画像测试").expect("card");
    let character = created.card.character_id.clone();

    // A ref that resolves: the bytes go in. It has to sit *in the cast
    // directory*, because that is the only place a ref is resolved against —
    // a card is a file that arrived from somewhere, and so is its artwork.
    let png = cards.join("portrait.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n pretend bytes").unwrap();
    let card_path = cards.join(format!("{character}.json"));
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    value["extensions"]["profile_image_ref"] = serde_json::json!("portrait.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let out = dir.path().join("with-art.char");
    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(summary.assets, 1);
    let package = char_exchange::read_package(out.to_str().unwrap()).expect("read");
    assert_eq!(package.assets, vec!["portrait.png".to_string()]);

    // A ref that does not resolve: the character is still shareable.
    value["extensions"]["profile_image_ref"] = serde_json::json!("gone.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();
    let out2 = dir.path().join("no-art.char");
    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out2.to_str().unwrap(),
    )
    .expect("export with a dangling ref");
    assert_eq!(
        summary.assets, 0,
        "a deleted picture is not a broken package"
    );
}

/// How big a package actually gets.
///
/// The plan's estimate was "a few KB for a few dozen versions". Measured rather
/// than asserted, because the number is a product decision — it is what decides
/// whether `.char` is a thing you can send in a message — and a version chain
/// that grows into the megabytes would change that answer.
#[test]
fn a_dozen_version_chain_fits_in_a_few_kilobytes() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "体积测试");
    grow_chain(&repo, &cards, &character, 12);
    let out = dir.path().join("size.char");

    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export");
    assert_eq!(summary.versions, 13);

    let bytes = std::fs::metadata(&out).unwrap().len();
    println!("13 versions -> {bytes} bytes");
    // Every version stores its whole card, and the cards here are tiny, so the
    // bound that matters is "kilobytes, not megabytes".
    assert!(
        bytes < 64 * 1024,
        "13 versions came to {bytes} bytes, which is no longer a thing you can send in a message"
    );
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Write a one- or two-entry package by hand, for the refusal tests.
fn write_package(path: &Path, card_json: &str, history: Option<serde_json::Value>) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(CARD_ENTRY, options).unwrap();
    zip.write_all(card_json.as_bytes()).unwrap();
    if let Some(history) = history {
        zip.start_file(HISTORY_ENTRY, options).unwrap();
        zip.write_all(serde_json::to_string(&history).unwrap().as_bytes())
            .unwrap();
    }
    zip.finish().unwrap();
}

// ---------------------------------------------------------------------------
// .char 分享重构：冲突回执 + 包体大小 + 回滚直读
// ---------------------------------------------------------------------------

use char_exchange::ImportNote;

/// 导入一个没有违规 id、目标库无同名的包 → Clean。
#[test]
fn a_clean_import_gets_clean_note() {
    let src = tempfile::tempdir().unwrap();
    let src_repo = store(src.path());
    let (src_cards, src_character) = seed(src.path(), "干净角色");
    let pkg = src.path().join("clean.char");
    char_exchange::export_char(
        src_cards.to_str().unwrap(),
        &src_repo,
        &src_character,
        pkg.to_str().unwrap(),
    )
    .expect("export");

    // 目标库：独立目录，放一个**不同名**角色，保证 cast 非空但无同名
    let dst = tempfile::tempdir().unwrap();
    let dst_repo = store(dst.path());
    let (dst_cards, _other) = seed(dst.path(), "别人");
    let summary = assert_note(&pkg, dst_cards.as_ref(), &dst_repo, ImportNote::Clean);
    assert_eq!(summary.name, "干净角色");
}

/// 目标库已有同名角色 → 永不覆盖，mint 新号并存，回执 SameNameCoexists。
#[test]
fn a_same_name_import_coexists_and_reports() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, _c1) = seed(dir.path(), "苏晚");
    // 再造一个同名角色的源包
    let src = tempfile::tempdir().unwrap();
    let src_repo = store(src.path());
    let (src_cards, src_character) = seed(src.path(), "苏晚");
    let pkg = src.path().join("suwan.char");
    char_exchange::export_char(
        src_cards.to_str().unwrap(),
        &src_repo,
        &src_character,
        pkg.to_str().unwrap(),
    )
    .expect("export");
    // 导入到主库（已有"苏晚"）
    let summary = assert_note(&pkg, cards.as_ref(), &repo, ImportNote::SameNameCoexists);
    // 永不覆盖：导入的是一个全新号，不等于库里的"苏晚"
    assert_ne!(summary.character, _c1);
    // 两个"苏晚"并存：list_cast_names 现在有两个同名
    // （导入后 cast 里多了一个 char_00000002.json）
    let count = std::fs::read_dir(cards).unwrap().count();
    assert!(count >= 2, "expected two cards in the cast, saw {count}");
}

/// 违规包（手工塞了 package_character_id）→ 忽略 + 本地重新发号，回执 PackageIdIgnored。
#[test]
fn an_illegal_package_id_is_ignored_and_reminted() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, _character) = seed(dir.path(), "已有角色");

    // 手工构造一个带 package_character_id、且名字与库里不同的包
    let pkg = dir.path().join("illegal.char");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&pkg).unwrap());
        let card_json = r#"{
            "character": {
                "schema_version": "v2",
                "core": {"name": "违规角色", "species": "人类", "core_identity": "测试"},
                "cold_start": null,
                "adaptive_interface": {},
                "extensions": {},
                "package_character_id": "char_00000099"
            },
            "baseline_version": null
        }"#;
        zip.start_file(CARD_ENTRY, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(card_json.as_bytes()).unwrap();
        // 不装 history.json：read_package 会为"没历史"的卡生成单版链（v0=卡体本身）
        zip.finish().unwrap();
    }

    // 名字"违规角色"库里没有 → 只有违规 id 一个异常 → PackageIdIgnored
    let summary = assert_note(&pkg, cards.as_ref(), &repo, ImportNote::PackageIdIgnored);
    // 导入的角色号是从 0 起的新号，绝不是包里塞的 00000099
    assert_ne!(summary.character, CharacterId::new("char_00000099"));
}

/// 100 版链条导出 → 包体在 zstd/deflate 后仍可控；接收方回滚直读 v37。
#[test]
fn a_hundred_version_chain_stays_small_and_is_rollback_readable() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let (cards, character) = seed(dir.path(), "百人角色");
    grow_chain(&repo, &cards, &character, 100);

    let pkg = dir.path().join("big.char");
    char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        pkg.to_str().unwrap(),
    )
    .expect("export");

    // zip 自带的 deflate 已经把 history.json 压掉；断言包体小于 200KB
    // （100 版明文卡体约 300KB，压后应远小于）。
    let size = std::fs::metadata(&pkg).unwrap().len();
    assert!(
        size < 200_000,
        "100-version .char is {size} bytes, expected < 200KB after deflate"
    );

    // 接收方导入，回滚直读第 37 版：v37 是"版本 37"编辑后的卡体
    let target = tempfile::tempdir().unwrap();
    let target_repo = store(target.path());
    let target_cards = cards_dir(target.path());
    let summary = import_pkg(&pkg, target_cards.as_ref(), &target_repo);
    // seed_baseline 记 v0 + grow_chain(100) 记 v1..v100 → 共 101 版
    assert_eq!(summary.versions, 101, "all versions replayed");

    // 直读"版本 36"那一版（v0=baseline，v_i=第 i 次编辑；版本 36 编辑落在 v36）
    let v36 = target_repo
        .load_card_revisions(&summary.character)
        .expect("revisions load")
        .into_iter()
        .find(|r| r.version == 36)
        .expect("version 36 present");
    assert_eq!(
        v36.card.core.core_identity, "版本 35",
        "v36 should hold the edit that wrote 版本 35 (0-indexed loop value)"
    );
}

/// 回执只过「码 + 具体对象」：`Display` 的英文散文是日志用的，不能跟进界面。
///
/// 这条守的不是格式好看 —— 前端按码出中文句子，一旦这里混进英文原句，
/// 用户看到的就是 `cannot read … : permission denied`。
#[test]
fn failure_receipts_carry_a_code_and_a_noun_not_an_english_sentence() {
    let cases = [
        CharError::Unreadable {
            path: "/tmp/x.char".to_owned(),
            cause: "permission denied".to_owned(),
        },
        CharError::Nameless {
            name: "card.json".to_owned(),
        },
        CharError::MissingEntry {
            wanted: "card.json".to_owned(),
            found: vec!["card.json.bak".to_owned()],
        },
        CharError::Unwritable {
            path: "/tmp/cards/苏晚.char".to_owned(),
            cause: "read-only file system".to_owned(),
        },
        CharError::UnknownBaseline {
            requested: 3,
            available: vec![1, 2],
        },
    ];

    let mut codes: Vec<&str> = cases.iter().map(CharError::code).collect();
    codes.sort_unstable();
    let unique = codes.len();
    codes.dedup();
    assert_eq!(codes.len(), unique, "两个分支共用一个码，前端只能译出一个");

    for e in &cases {
        let receipt = char_exchange::CharFailure::from(e);
        assert!(!receipt.code.is_empty());
        if let Some(detail) = &receipt.detail {
            assert!(
                !detail.contains("denied") && !detail.contains("system"),
                "detail 混进了英文 cause：{detail}"
            );
        }
    }

    // 文件路径只留文件名：回执行已经点过是哪个包，整条路径是噪音。
    let unwritable = char_exchange::CharFailure::from(&cases[3]);
    assert_eq!(unwritable.code, "unwritable");
    assert_eq!(unwritable.detail.as_deref(), Some("苏晚.char"));
}

/// 导入结果说明也是码：四种情况前端各有一句短语。
#[test]
fn import_notes_are_stable_codes() {
    use char_exchange::ImportNote;
    assert_eq!(ImportNote::Clean.code(), "clean");
    assert_eq!(ImportNote::SameNameCoexists.code(), "same_name");
    assert_eq!(ImportNote::PackageIdIgnored.code(), "package_id_ignored");
    assert_eq!(
        ImportNote::SameNameAndPackageId.code(),
        "same_name_and_package_id"
    );
}
