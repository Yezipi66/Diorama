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
    )
    .expect("write")
    .profile_image_ref
    .clone()
    .unwrap();

    let cleared = char_exchange::save_portrait_assets(cards_dir, &character, &[], &[PortraitSlot::Portrait])
        .expect("clear");
    assert!(cleared.profile_image_ref.is_none(), "clear drops the profile ref");
    assert!(!cards.join(&written).exists(), "the cleared slot's own image file is removed");
}
