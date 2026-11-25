//! A locally-authored 立绘/头像 must become part of the character file so it
//! travels with a `.char`. Before this, such an image lived only in the
//! browser's localStorage and was invisible to the exporter: the `.char` was
//! missing the picture the character actually had.
//!
//! `save_portrait_revision` writes the image into the cast and points the card's
//! `extensions.profile_image_ref` / `avatar_ref` at it — the same shape the
//! importer produces — so `export_char` bundles it for free.

use dio_app::cards;
use dio_app::char_exchange::{self, PortraitImage, PortraitSave, PortraitSlot};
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
fn seed() -> (
    std::path::PathBuf,
    CharacterId,
    SqliteCharacterMemoryRepository,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let cards = {
        let path = dir.path().join("cards");
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let store = SqliteCharacterMemoryRepository::open(dir.path().join("store.sqlite"))
        .expect("store opens");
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

    let outcome = char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![
                PortraitImage {
                    slot: PortraitSlot::Portrait,
                    ext: "png".into(),
                    bytes: TINY_PNG.to_vec(),
                },
                PortraitImage {
                    slot: PortraitSlot::Avatar,
                    ext: "png".into(),
                    bytes: TINY_PNG.to_vec(),
                },
            ],
            clear: vec![],
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.2, "w": 0.5, "h": 0.6})),
            avatar_crop: Some(serde_json::json!({"x": 0.3, "y": 0.1, "size": 0.25})),
            reason: "portrait: test".into(),
            recorded_at: 1_000,
        },
    )
    .expect("portrait saved");
    let summary = &outcome.summary;

    // The crop boxes are persisted on the card, so re-entering the editor restores them.
    let disk: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(cards.join(format!("{character}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        disk["extensions"]["portrait_crop"]["w"],
        serde_json::json!(0.5)
    );
    assert_eq!(
        disk["extensions"]["avatar_crop"]["size"],
        serde_json::json!(0.25)
    );

    // The card now names per-character files, not a shared flat `portrait.png`.
    let profile = summary.profile_image_ref.clone().expect("profile ref set");
    let avatar = summary.avatar_ref.clone().expect("avatar ref set");
    assert!(
        profile.ends_with(".png") && profile.starts_with(&format!("{character}_")),
        "per-character profile file {profile}"
    );
    assert!(
        avatar.ends_with(".png") && avatar.starts_with(&format!("{character}_")),
        "per-character avatar file {avatar}"
    );
    assert_ne!(profile, avatar, "portrait and avatar are distinct files");

    // The image bytes landed in the cast.
    assert_eq!(
        std::fs::read(cards.join(&profile)).unwrap(),
        TINY_PNG,
        "portrait bytes round-trip unchanged"
    );

    // And the exporter — which only ships what the card references — carries both.
    let out = cards.parent().unwrap().join(format!("{character}.char"));
    char_exchange::export_char(cards_dir, &store, &character, out.to_str().unwrap())
        .expect("export");

    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| {
            archive
                .by_index(i)
                .unwrap()
                .enclosed_name()
                .unwrap()
                .display()
                .to_string()
        })
        .collect();
    assert!(
        names.iter().any(|n| n.ends_with("portrait.png")),
        "export carries portrait entry, got {names:?}"
    );
    assert!(
        names.iter().any(|n| n.ends_with("avatar.png")),
        "export carries avatar entry, got {names:?}"
    );
}

#[test]
fn clearing_removes_the_reference() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    let written = char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![PortraitImage {
                slot: PortraitSlot::Portrait,
                ext: "png".into(),
                bytes: TINY_PNG.to_vec(),
            }],
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: test".into(),
            recorded_at: 1_000,
        },
    )
    .expect("write")
    .summary
    .profile_image_ref
    .unwrap();

    let cleared = char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![],
            clear: vec![PortraitSlot::Portrait],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: test".into(),
            recorded_at: 2_000,
        },
    )
    .expect("clear")
    .summary;
    assert!(
        cleared.profile_image_ref.is_none(),
        "clear drops the profile ref"
    );
    assert!(
        !cards.join(&written).exists(),
        "the cleared slot's own image file is removed"
    );
}

fn trio() -> [char_exchange::PortraitImage; 2] {
    [
        PortraitImage {
            slot: PortraitSlot::Raw,
            ext: "png".into(),
            bytes: TINY_PNG.to_vec(),
        },
        PortraitImage {
            slot: PortraitSlot::Portrait,
            ext: "png".into(),
            bytes: TINY_PNG.to_vec(),
        },
    ]
}

#[test]
fn reupload_with_archive_keeps_previous_generation() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();
    let id = format!("{character}");

    // Generation 1: raw + framed 立绘, flat, no archive.
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: trio().into_iter().collect(),
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: gen 1".into(),
            recorded_at: 1_000,
        },
    )
    .expect("generation 1");

    // Generation 2: a re-upload that retires generation 1 into the archive.
    let outcome = char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: trio().into_iter().collect(),
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: gen 2".into(),
            recorded_at: 2_000,
        },
    )
    .expect("generation 2");
    let summary = outcome.summary;
    assert_eq!(
        outcome.archived_into,
        Some(2),
        "gen 2 retires gen 1 into v2"
    );

    // The card now points at the flat, current-generation files.
    let raw = summary.raw_ref.clone().unwrap();
    let profile = summary.profile_image_ref.clone().unwrap();
    assert!(raw.starts_with(&format!("{id}_raw")), "flat raw ref");
    assert!(
        profile.starts_with(&format!("{id}_portrait")),
        "flat portrait ref"
    );

    // And the previous generation is kept, not overwritten, under the archive.
    let versions =
        char_exchange::list_portrait_versions(cards_dir, &character).expect("archive listed");
    assert_eq!(
        versions.len(),
        1,
        "one archived generation, got {versions:?}"
    );
    assert_eq!(
        versions[0].version, 2,
        "archive number is the retiring revision"
    );
    assert_eq!(versions[0].card_version, Some(2));
    assert_eq!(versions[0].reason.as_deref(), Some("portrait: gen 2"));
    let v1 = &versions[0];
    assert!(
        cards.join(v1.raw.as_ref().unwrap()).exists(),
        "v1 kept its raw copy"
    );
    assert!(
        cards.join(v1.portrait.as_ref().unwrap()).exists(),
        "v1 kept its 立绘"
    );

    // Deleting that generation empties the archive without touching the current trio.
    char_exchange::delete_portrait_version(cards_dir, &character, 2).expect("delete");
    let versions = char_exchange::list_portrait_versions(cards_dir, &character).expect("re-list");
    assert!(
        versions.is_empty(),
        "archive empty after delete, got {versions:?}"
    );
    assert!(cards.join(&raw).exists(), "current generation survives");
}

const GEN1_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
];

fn portrait_image(bytes: &[u8], slot: PortraitSlot) -> PortraitImage {
    PortraitImage {
        slot,
        ext: "png".into(),
        bytes: bytes.to_vec(),
    }
}

#[test]
fn rollback_restores_the_target_generation() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    // Generation 1: GEN1 with crop A.
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![
                portrait_image(GEN1_PNG, PortraitSlot::Raw),
                portrait_image(GEN1_PNG, PortraitSlot::Portrait),
            ],
            clear: vec![],
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4})),
            avatar_crop: Some(serde_json::json!({"x": 0.0, "y": 0.0, "size": 0.1})),
            reason: "portrait: gen 1".into(),
            recorded_at: 1_000,
        },
    )
    .expect("generation 1");

    // Generation 2: TINY_PNG with crop B — retires generation 1 into v2/.
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![
                portrait_image(TINY_PNG, PortraitSlot::Raw),
                portrait_image(TINY_PNG, PortraitSlot::Portrait),
            ],
            clear: vec![],
            portrait_crop: Some(serde_json::json!({"x": 0.7, "y": 0.8, "w": 0.2, "h": 0.2})),
            avatar_crop: None,
            reason: "portrait: gen 2".into(),
            recorded_at: 2_000,
        },
    )
    .expect("generation 2");

    // Rollback to v1: the chain lands a new version and the portrait files come back.
    let (revision, notes) = char_exchange::rollback_preserving_portraits(
        &store,
        cards_dir,
        &character,
        1,
        "rollback: test",
        3_000,
    )
    .expect("rollback");
    assert_eq!(revision.version, 3);
    println!("rollback notes: {notes:?}");

    // Disk refs crop restored to gen 1's values.
    let disk: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(cards.join(format!("{character}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        disk["extensions"]["portrait_crop"]["w"],
        serde_json::json!(0.3),
        "crop restored to the target generation"
    );
    assert_eq!(
        disk["extensions"]["avatar_crop"]["size"],
        serde_json::json!(0.1)
    );

    // The flat files hold generation 1's bytes again.
    let profile = disk["extensions"]["profile_image_ref"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(std::fs::read(cards.join(&profile)).unwrap(), GEN1_PNG);

    // And generation 2 is preserved in the archive under the rollback version.
    assert!(
        cards.join("char_00000000_old/v3/portrait.png").exists() || {
            // id is minted per-test; find it via the cast dir listing.
            let entries: Vec<_> = std::fs::read_dir(&cards)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            let old_dir = entries
                .iter()
                .find(|n| n.ends_with("_old"))
                .cloned()
                .unwrap();
            assert!(cards.join(format!("{old_dir}/v3/portrait.png")).exists());
            true
        }
    );
}

#[test]
fn rollback_to_head_is_a_noop_refusal() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![portrait_image(TINY_PNG, PortraitSlot::Portrait)],
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: gen 1".into(),
            recorded_at: 1_000,
        },
    )
    .expect("generation 1");

    let err = char_exchange::rollback_preserving_portraits(
        &store,
        cards_dir,
        &character,
        1,
        "rollback: noop",
        2_000,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("already reads the proposed value"),
        "head rollback refused the same way, got: {err}"
    );
}

#[test]
fn rollback_is_session_less_and_always_lands() {
    // 角色卡是全局作者资产：回滚不依托会话，没开局也要能回滚 + 恢复立绘。
    // 这里的"没开局"是默认状态，不是特例——调用点不再传 session。
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();

    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![
                portrait_image(GEN1_PNG, PortraitSlot::Raw),
                portrait_image(GEN1_PNG, PortraitSlot::Portrait),
            ],
            clear: vec![],
            portrait_crop: Some(serde_json::json!({"x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4})),
            avatar_crop: None,
            reason: "portrait: gen 1".into(),
            recorded_at: 1_000,
        },
    )
    .expect("generation 1");
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: vec![
                portrait_image(TINY_PNG, PortraitSlot::Raw),
                portrait_image(TINY_PNG, PortraitSlot::Portrait),
            ],
            clear: vec![],
            portrait_crop: Some(serde_json::json!({"x": 0.7, "y": 0.8, "w": 0.2, "h": 0.2})),
            avatar_crop: None,
            reason: "portrait: gen 2".into(),
            recorded_at: 2_000,
        },
    )
    .expect("generation 2");

    let (revision, _notes) = char_exchange::rollback_preserving_portraits(
        &store,
        cards_dir,
        &character,
        1,
        "portrait: 回滚到 v1",
        3_000,
    )
    .expect("rollback without a session must land");
    assert_eq!(revision.version, 3, "rollback appends a new version");

    let disk: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(cards.join(format!("{character}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        disk["extensions"]["portrait_crop"]["w"],
        serde_json::json!(0.3),
        "crop restored to the target generation even without a session"
    );
    let profile = disk["extensions"]["profile_image_ref"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        std::fs::read(cards.join(&profile)).unwrap(),
        GEN1_PNG,
        "the target generation's bytes are back on disk"
    );
}

#[test]
fn export_carries_the_archive_and_import_localizes_the_refs() {
    let (cards, character, store, _keep) = seed();
    let cards_dir = cards.to_str().unwrap();
    let source_id = format!("{character}");

    // Two generations so the archive has something to ship.
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: trio().into_iter().collect(),
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: gen 1".into(),
            recorded_at: 1_000,
        },
    )
    .expect("generation 1");
    char_exchange::save_portrait_revision(
        &store,
        cards_dir,
        &character,
        PortraitSave {
            images: trio().into_iter().collect(),
            clear: vec![],
            portrait_crop: None,
            avatar_crop: None,
            reason: "portrait: gen 2".into(),
            recorded_at: 2_000,
        },
    )
    .expect("generation 2, archived");

    let out = cards.parent().unwrap().join(format!("{source_id}.char"));
    char_exchange::export_char(cards_dir, &store, &character, out.to_str().unwrap())
        .expect("export");

    // The exported card's references are id-free — no source id leaks out.
    let file = std::fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let names: Vec<String> = (0..archive.len())
        .map(|i| {
            archive
                .by_index(i)
                .unwrap()
                .enclosed_name()
                .unwrap()
                .display()
                .to_string()
        })
        .collect();
    let mut card_json = String::new();
    archive
        .by_name("card.json")
        .unwrap()
        .read_to_string(&mut card_json)
        .unwrap();
    assert!(
        !card_json.contains(&format!("{source_id}_")),
        "refs are id-free, got: {card_json}"
    );
    assert!(
        names.iter().any(|n| n == "old/v2/raw.png"),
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
        SqliteCharacterMemoryRepository::open(target_dir.path().join("store.sqlite"))
            .expect("store");
    let summary = char_exchange::import_char(
        target_cards.to_str().unwrap(),
        &target_store,
        out.to_str().unwrap(),
    )
    .expect("import");
    let new_id = format!("{}", summary.character);
    let landed = target_cards.join(format!("{new_id}_portrait.png"));
    assert_eq!(
        std::fs::read(&landed).expect("the picture landed"),
        TINY_PNG,
        "bytes round-trip under the localized name"
    );
}
