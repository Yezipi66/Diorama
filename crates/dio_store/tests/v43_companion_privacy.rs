//! v43：追随 / 寄宿 / 现身存在 `character_states` 的五列上，发言的私密记录
//! 存在 `turn_privacy`。

use dio_core::memory::PrivacyRow;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CharacterId, CompanionState, SessionId};
use dio_store::{SqliteCharacterMemoryRepository, SCHEMA_VERSION};

fn open(path: &std::path::Path) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(path).unwrap()
}

#[test]
#[allow(clippy::assertions_on_constants)] // 版本号是常量，这条就是守住它不回退
fn the_schema_is_at_v43() {
    assert!(SCHEMA_VERSION >= 43);
}

#[test]
fn a_companion_state_round_trips_and_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("store.db");
    let session = SessionId::new("story_00000001");
    let ghost = CharacterId::new("char_00000001");
    let user = CharacterId::new("user_00000001");
    {
        let repo = open(&path);
        // 先有一行位置，随身关系的窄写不能把它冲掉。
        repo.save_character_state(
            &session,
            &ghost,
            Some(&CharacterPosition::new("斗气", "乌坦城", "萧家")),
            Some(HealthStatus::Injured),
        )
        .unwrap();
        let mut state = CompanionState::default();
        state.set_residence(user.clone());
        state.set_manifested(true).unwrap();
        state.may_manifest = true;
        repo.save_companion_state(&session, &ghost, &state).unwrap();
    }
    let repo = open(&path);
    let back = repo.load_companion_state(&session, &ghost).unwrap();
    assert_eq!(back.reside.as_ref(), Some(&user));
    assert!(back.manifested);
    assert!(back.may_manifest);
    assert!(!back.may_leave);
    let (health, pos) = repo
        .load_character_state(&session, &ghost)
        .unwrap()
        .unwrap();
    assert_eq!(health, HealthStatus::Injured, "窄写不能动健康");
    assert_eq!(pos.scene.as_str(), "萧家", "窄写不能动位置");

    let book = repo.all_companion_states(&session).unwrap();
    assert_eq!(book.residents_of(&user), vec![ghost.clone()]);
    assert!(!book.is_hidden(&ghost));
}

#[test]
fn a_manifest_without_residence_is_never_stored() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let session = SessionId::new("story_00000001");
    let who = CharacterId::new("char_00000002");
    let forged = CompanionState {
        manifested: true,
        ..Default::default()
    };
    repo.save_companion_state(&session, &who, &forged).unwrap();
    assert!(
        !repo
            .load_companion_state(&session, &who)
            .unwrap()
            .manifested
    );
}

#[test]
fn turn_privacy_round_trips_including_an_empty_audience() {
    let dir = tempfile::tempdir().unwrap();
    let repo = open(&dir.path().join("store.db"));
    let session = SessionId::new("story_00000001");
    let user = CharacterId::new("user_00000001");
    let ghost = CharacterId::new("char_00000001");
    repo.save_turn_privacy(
        &session,
        "T-1",
        &PrivacyRow {
            audience: Some(vec![user.clone()]),
            inner_readers: Vec::new(),
        },
    )
    .unwrap();
    repo.save_turn_privacy(
        &session,
        "T-2",
        &PrivacyRow {
            audience: Some(Vec::new()),
            inner_readers: Vec::new(),
        },
    )
    .unwrap();
    repo.save_turn_privacy(
        &session,
        "T-3",
        &PrivacyRow {
            audience: None,
            inner_readers: vec![ghost.clone()],
        },
    )
    .unwrap();
    // 公开且无读者：不写行。
    repo.save_turn_privacy(&session, "T-4", &PrivacyRow::default())
        .unwrap();
    let privacy = repo.load_turn_privacy(&session).unwrap();
    assert_eq!(
        privacy.row("T-1").unwrap().audience.as_deref(),
        Some(&[user][..])
    );
    assert_eq!(
        privacy.row("T-2").unwrap().audience.as_deref(),
        Some(&[][..])
    );
    assert_eq!(privacy.row("T-3").unwrap().audience, None);
    assert_eq!(privacy.row("T-3").unwrap().inner_readers, vec![ghost]);
    assert!(privacy.row("T-4").is_none());
}
