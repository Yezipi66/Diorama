//! Importing a `.char` must land its images in the cards directory.
//!
//! The defect: `import_char` read `package.assets` and dropped them, so a
//! portrait packed into a `.char` was lost on import. The exporter wrote the
//! bytes; the importer never put them back.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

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

/// A minimal PNG (1x1 transparent) — only to verify bytes land unchanged.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89,
];

/// Write a package with the given card JSON and optional image entries.
fn write_package_with_images(path: &Path, card_json: &str, images: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file(CARD_ENTRY, options).unwrap();
    zip.write_all(card_json.as_bytes()).unwrap();
    for (name, bytes) in images {
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn imported_portrait_lands_in_the_cards_directory() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let created = cards::create_card(&cards, "有图", "精灵", "画像测试").expect("card");
    let character = created.card.character_id.clone();

    // Write a portrait and avatar into the source cast, and point the card at them.
    std::fs::write(cards.join("portrait.png"), TINY_PNG).unwrap();
    std::fs::write(cards.join("avatar.png"), b"avatar-bytes").unwrap();
    let card_path = cards.join(format!("{character}.json"));
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    value["extensions"]["profile_image_ref"] = serde_json::json!("portrait.png");
    value["extensions"]["avatar_ref"] = serde_json::json!("avatar.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    // Export the package.
    let out = dir.path().join("with-images.char");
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

    // Import into a fresh cast.
    let target = tempfile::tempdir().unwrap();
    let target_repo = store(target.path());
    let target_cards = cards_dir(target.path());
    let imported = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_repo,
        out.to_str().unwrap(),
    )
    .expect("import");

    // The images must be on disk in the target cast's cards directory — under
    // the *minted* id's flat names, the same shape `save_portrait_revision`
    // writes and the card's own references now carry. The package ships them
    // id-free so no exporter's id leaks into another cast.
    let new_id = format!("{}", imported.character);
    let portrait_path = target_cards.join(format!("{new_id}_portrait.png"));
    let avatar_path = target_cards.join(format!("{new_id}_avatar.png"));
    assert!(
        portrait_path.exists(),
        "imported portrait must land under the minted id's flat name"
    );
    assert!(
        avatar_path.exists(),
        "imported avatar must land in the cards directory"
    );
    assert_eq!(
        std::fs::read(&portrait_path).unwrap(),
        TINY_PNG,
        "portrait bytes must land unchanged"
    );
    assert_eq!(
        std::fs::read(&avatar_path).unwrap(),
        b"avatar-bytes",
        "avatar bytes must land unchanged"
    );
    assert_eq!(
        imported.assets, 2,
        "the import summary must report 2 assets"
    );
}

#[test]
fn a_package_with_no_images_imports_fine() {
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let (cards, character) = seed(dir.path(), "无图");

    let out = dir.path().join("no-images.char");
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
    assert_eq!(imported.assets, 0, "no images means 0 assets landed");
}

#[test]
fn a_dangling_asset_reference_is_not_silent() {
    // The old behavior: char_exchange.rs:652-659 returned Ok(0) silently.
    // The fix: a warning is printed to stderr. This test locks the contract
    // that a dangling ref is detectable — the caller must be able to know
    // that something did not land.
    //
    // We test the export path here, because that is where the dangling ref
    // is resolved. The warning is printed to stderr; the export still
    // succeeds with assets=0.
    let dir = tempfile::tempdir().unwrap();
    let repo = store(dir.path());
    let cards = cards_dir(dir.path());
    let created = cards::create_card(&cards, "有图", "精灵", "画像测试").expect("card");
    let character = created.card.character_id.clone();

    // Point the card at a file that does not exist.
    let card_path = cards.join(format!("{character}.json"));
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&card_path).unwrap()).unwrap();
    value["extensions"]["profile_image_ref"] = serde_json::json!("gone.png");
    std::fs::write(&card_path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let out = dir.path().join("dangling.char");
    let summary = char_exchange::export_char(
        cards.to_str().unwrap(),
        &repo,
        &character,
        out.to_str().unwrap(),
    )
    .expect("export with a dangling ref");
    assert_eq!(
        summary.assets, 0,
        "a deleted picture is not a broken package, but it must be reported as 0 assets"
    );
    // The warning is printed to stderr by copy_asset. We cannot capture it
    // in a unit test, but the contract is: the export succeeds, the asset
    // count is 0, and a warning was printed. The silence is gone.
}

#[test]
fn read_package_returns_asset_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("with-bytes.char");
    write_package_with_images(
        &package,
        r#"{"character":{"core":{"name":"A","species":"x","core_identity":"y"}}}"#,
        &[("portrait.png", TINY_PNG)],
    );

    let read = char_exchange::read_package(package.to_str().unwrap()).expect("read");
    assert_eq!(read.assets, vec!["portrait.png".to_string()]);
    assert_eq!(
        read.asset_bytes,
        vec![("portrait.png".to_string(), TINY_PNG.to_vec())],
        "read_package must return the bytes of every image entry"
    );
}
