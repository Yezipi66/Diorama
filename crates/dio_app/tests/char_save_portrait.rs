//! A locally-authored 立绘/头像 must become part of the character file so it
//! travels with a `.char`. Before this, such an image lived only in the
//! browser's localStorage and was invisible to the exporter: the `.char` was
//! missing the picture the character actually had.
//!
//! `save_portrait_assets` writes the image into the cast and points the card's
//! `extensions.profile_image_ref` / `avatar_ref` at it — the same shape the
//! importer produces — so `export_char` bundles it for free.

use dio_app::cards;
use dio_app::char_exchange::{self, PortraitImage, PortraitSlot};
use dio_core::session::CharacterId;
use dio_store::SqliteCharacterMemoryRepository;
use std::io::Read;

/// A 1x1 transparent PNG — the bytes are what we assert round-trips unchanged.
const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89,
];

/// One character in a fresh cast, with the card directory and a live store.
///
/// The `TempDir` is returned so the caller holds it (and cleans up on drop)
/// for as long as the card files and store stay in use.
fn seed() -> (std::path::PathBuf, CharacterId, SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cards = {
        let path = dir.path().join("cards");
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let store =
        SqliteCharacterMemoryRepository::open(dir.path().join("store.sqlite")).expect("store opens");
    let character = cards::create_card(&cards, "林间", "人类", "存立绘的角色")
        .expect("card created")
        .card
        .character_id;
    (cards, character, store, dir)
}

#[test]
fn saved_portrait_is_referenced_and_exported() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    let summary = char_exchange::save_portrait_assets(
        cards_dir,
        &character,
        &[
            PortraitImage { slot: PortraitSlot::Portrait, ext: "png".into(), bytes: TINY_PNG.to_vec() },
            PortraitImage { slot: PortraitSlot::Avatar, ext: "png".into(), bytes: TINY_PNG.to_vec() },
        ],
        &[],
        false,
    )
    .expect("portrait saved");

    // The card now names per-character files, not a shared flat `portrait.png`.
    let profile = summary.profile_image_ref.clone().expect("profile ref set");
    let avatar = summary.avatar_ref.clone().expect("avatar ref set");
    assert!(profile.ends_with(".png") && profile.starts_with(&format!("{character}_")), "per-character profile file {profile}");
    assert!(avatar.ends_with(".png") && avatar.starts_with(&format!("{character}_")), "per-character avatar file {avatar}");
    assert_ne!(profile, avatar, "portrait and avatar are distinct files");

    // The image bytes landed in the cast.
    assert_eq!(std::fs::read(cards.join(&profile)).unwrap(), TINY_PNG, "portrait bytes round-trip unchanged");

    // And the exporter — which only ships what the card references — carries both.
    let out = cards.parent().unwrap().join(format!("{character}.char"));
    char_exchange::export_char(cards_dir, &store, &character, out.to_str().unwrap()).expect("export");

    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().enclosed_name().unwrap().display().to_string())
        .collect();
    assert!(names.iter().any(|n| n.ends_with("portrait.png")), "export carries portrait entry, got {names:?}");
    assert!(names.iter().any(|n| n.ends_with("avatar.png")), "export carries avatar entry, got {names:?}");
}

#[test]
fn clearing_removes_the_reference() {
    let (cards, character, _store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    let written = char_exchange::save_portrait_assets(
        cards_dir,
        &character,
        &[PortraitImage { slot: PortraitSlot::Portrait, ext: "png".into(), bytes: TINY_PNG.to_vec() }],
        &[],
        false,
    )
    .expect("write")
    .profile_image_ref
    .clone()
    .unwrap();

    let cleared =
        char_exchange::save_portrait_assets(cards_dir, &character, &[], &[PortraitSlot::Portrait], false)
            .expect("clear");
    assert!(cleared.profile_image_ref.is_none(), "clear drops the profile ref");
    assert!(!cards.join(&written).exists(), "the cleared slot's own image file is removed");
}

fn trio() -> [char_exchange::PortraitImage; 2] {
    [
        PortraitImage { slot: PortraitSlot::Raw, ext: "png".into(), bytes: TINY_PNG.to_vec() },
        PortraitImage { slot: PortraitSlot::Portrait, ext: "png".into(), bytes: TINY_PNG.to_vec() },
    ]
}

#[test]
fn reupload_with_archive_keeps_previous_generation() {
    let (cards, character, _store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();
    let id = format!("{character}");

    // Generation 1: raw + framed 立绘, flat, no archive.
    char_exchange::save_portrait_assets(cards_dir, &character, &trio(), &[], false)
        .expect("generation 1");

    // Generation 2: a re-upload that archives the one about to be replaced.
    let summary =
        char_exchange::save_portrait_assets(cards_dir, &character, &trio(), &[], true)
            .expect("generation 2");

    // The card now points at the flat, current-generation files.
    let raw = summary.raw_ref.clone().unwrap();
    let profile = summary.profile_image_ref.clone().unwrap();
    assert!(raw.starts_with(&format!("{id}_raw")), "flat raw ref");
    assert!(profile.starts_with(&format!("{id}_portrait")), "flat portrait ref");

    // And the previous generation is kept, not overwritten, under the archive.
    let versions =
        char_exchange::list_portrait_versions(cards_dir, &character).expect("archive listed");
    assert_eq!(versions.len(), 1, "one archived generation, got {versions:?}");
    assert_eq!(versions[0].version, 1);
    let v1 = &versions[0];
    assert!(cards.join(v1.raw.as_ref().unwrap()).exists(), "v1 kept its raw copy");
    assert!(cards.join(v1.portrait.as_ref().unwrap()).exists(), "v1 kept its 立绘");

    // Deleting that generation empties the archive without touching the current trio.
    char_exchange::delete_portrait_version(cards_dir, &character, 1).expect("delete");
    let versions = char_exchange::list_portrait_versions(cards_dir, &character).expect("re-list");
    assert!(versions.is_empty(), "archive empty after delete, got {versions:?}");
    assert!(cards.join(&raw).exists(), "current generation survives");
}

#[test]
fn export_carries_the_archive_and_import_localizes_the_refs() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();
    let source_id = format!("{character}");

    // Two generations so the archive has something to ship.
    char_exchange::save_portrait_assets(cards_dir, &character, &trio(), &[], false)
        .expect("generation 1");
    char_exchange::save_portrait_assets(cards_dir, &character, &trio(), &[], true)
        .expect("generation 2, archived");

    let out = cards.parent().unwrap().join(format!("{source_id}.char"));
    char_exchange::export_char(cards_dir, &store, &character, out.to_str().unwrap())
        .expect("export");

    // The exported card's references are id-free — no source id leaks out.
    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().enclosed_name().unwrap().display().to_string())
        .collect();
    let mut card_json = String::new();
    archive.by_name("card.json").unwrap().read_to_string(&mut card_json).unwrap();
    assert!(!card_json.contains(&format!("{source_id}_")), "refs are id-free, got: {card_json}");
    assert!(
        names.iter().any(|n| n == "old/v1/raw.png"),
        "the archived generation ships under old/, got {names:?}"
    );

    // A fresh cast receives the character under a minted id, and every reference
    // is re-attached to that id — the round trip no longer strands a picture.
    let target_dir = tempfile::tempdir().unwrap();
    let target_cards = {
        let p = target_dir.path().join("cards");
        std::fs::create_dir_all(&p).unwrap();
        p
    };
    let target_store =
        SqliteCharacterMemoryRepository::open(target_dir.path().join("store.sqlite")).expect("store");
    let summary = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_store,
        out.to_str().unwrap(),
    )
    .expect("import");
    let new_id = format!("{}", summary.character);
    let landed = target_cards.join(format!("{new_id}_portrait.png"));
    assert_eq!(std::fs::read(&landed).expect("the picture landed"), TINY_PNG, "bytes round-trip under the localized name");
}
