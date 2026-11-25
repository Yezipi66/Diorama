//! Stage 2 of the per-session card instance: the bind path takes the snapshot,
//! and a restart restores it instead of re-taking it from the chain head.
//!
//! # What this is here to catch
//!
//! Stage 1 gave the kernel and the store a [`CardInstance`], but nothing in the
//! conversation ever created one. These tests drive the real bind path through
//! [`run_chat_multi_char`] with a stub model — the same seam the conversation
//! tests use — and then read the instance back out of the database, so the
//! claims being pinned are about the wiring, not about the primitive:
//!
//! * a first bind snapshots the head and persists it;
//! * a restart restores the stored instance even after the global head moved;
//! * a session that predates instances gets one backfilled from the head;
//! * a global edit alone does not move a bound session's instance.
//!
//! The global head is moved with [`card_apply::apply_manual_edit`] called
//! directly, never through `commit_card_change`, so the stage-3 auto-rebase is
//! deliberately kept out of the picture.

use std::path::PathBuf;

use dio_app::card_apply;
use dio_app::cards::{create_card_in, CardLibrary, IdNamespace};
use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::{CardInstance, CharacterId, SessionId};
use dio_store::SqliteCharacterMemoryRepository;

const SESSION: &str = "inst_stage2";

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    a: String,
    b: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let a = create_card_in(
        &cards,
        IdNamespace::Cast,
        "SuWan",
        "human",
        "a painter who keeps a studio by the river",
    )
    .expect("cast card A");
    let b = create_card_in(
        &cards,
        IdNamespace::Cast,
        "LinYue",
        "human",
        "a healer who tends the market shrine",
    )
    .expect("cast card B");
    let me = create_card_in(
        &cards,
        IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card");

    Fixture {
        _dir: dir,
        cards,
        db,
        a: a.card.character_id.to_string(),
        b: b.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

fn session() -> SessionId {
    SessionId::new(SESSION)
}

fn id(raw: &str) -> CharacterId {
    CharacterId::try_new(raw).expect("character id")
}

fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        SESSION.to_owned(),
        "--characters".to_owned(),
        format!("{a}@长安:酒馆:大厅,{b}@长安:酒馆:后院", a = f.a, b = f.b),
    ])
    .expect("arguments parse")
}

/// The roster as a fresh process would build it: authored cards off disk. The
/// bind path is what converges these onto the session's instances, so handing
/// the run the authored cards each time is the honest restart simulation.
fn characters(
    f: &Fixture,
) -> Vec<(
    CharacterId,
    dio_core::character_card::CharacterCard,
    CharacterPosition,
    HealthStatus,
)> {
    let library = CardLibrary::load_dir(&f.cards).expect("cards load");
    [(&f.a, "长安:酒馆:大厅"), (&f.b, "长安:酒馆:后院")]
        .iter()
        .map(|(raw, pos)| {
            let who = id(raw);
            let card = library.get(&who).expect("card on file").card.clone();
            let mut parts = pos.splitn(3, ':');
            let position = CharacterPosition::new(
                parts.next().unwrap(),
                parts.next().unwrap(),
                parts.next().unwrap(),
            );
            (who, card, position, HealthStatus::Normal)
        })
        .collect()
}

/// Play one short conversation through the real multi-character bind path.
fn run(f: &Fixture) {
    let mut out: Vec<u8> = Vec::new();
    // Millisecond backoff so an idle queue cannot stretch the test out; what is
    // under test is the bind, not the scheduler's wall clock.
    let settings = dio_app::Settings {
        state_settle_wait: std::time::Duration::from_millis(50),
        queue_retry_base_delay: Some(std::time::Duration::from_millis(10)),
        queue_retry_max_backoff: Some(std::time::Duration::from_millis(60)),
        ..dio_app::Settings::default()
    };
    run_chat_multi_char(
        &args(f),
        &settings,
        &mut PipedLines::new("你好\n/quit\n".as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::new(),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
        None, // director: round-robin
        None, // state LLM: no settlement
        characters(f),
    )
    .expect("the conversation runs");
}

fn reopen(f: &Fixture) -> SqliteCharacterMemoryRepository {
    SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

fn instance_of(repo: &SqliteCharacterMemoryRepository, who: &CharacterId) -> CardInstance {
    repo.load_card_instance(&session(), who)
        .expect("the instance reads")
        .expect("an instance was taken at bind")
}

/// Move the global head without touching any session instance: a direct manual
/// edit, deliberately not routed through `commit_card_change`.
fn move_head(repo: &SqliteCharacterMemoryRepository, who: &CharacterId, new_name: &str) {
    let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
    card_apply::apply_manual_edit(repo, who, "core.name", new_name, now)
        .expect("the author may rename their own character");
}

// ---------------------------------------------------------------------------
// A first bind snapshots the head
// ---------------------------------------------------------------------------

/// The bind takes this session's snapshot from the chain head and persists it,
/// so a reader that was not part of the run can see exactly what the
/// conversation is talking to.
#[test]
fn bind_snapshots_the_head_and_persists_it() {
    let f = fixture();
    run(&f);

    let repo = reopen(&f);
    let who = id(&f.a);
    let head = card_apply::head_revision(&repo, &who).expect("a head exists after bind");
    let instance = instance_of(&repo, &who);

    assert_eq!(
        instance.base_version, head.version,
        "the instance is taken from the head's version"
    );
    assert_eq!(
        instance.card, head.card,
        "and carries the head's content, not the authoring file's guess"
    );
    assert_eq!(
        instance.content_hash,
        dio_core::card_field::card_content_hash(&head.card),
        "the hash describes the card it holds"
    );

    // The second character was bound through the same path, so it too has an
    // instance — the snapshot is per character, not just the first one.
    let other_id = id(&f.b);
    let other_head = card_apply::head_revision(&repo, &other_id).expect("b has a head");
    let other = instance_of(&repo, &other_id);
    assert_eq!(other.base_version, other_head.version);
    assert_eq!(other.card, other_head.card);
}

// ---------------------------------------------------------------------------
// A restart restores the instance, not the head
// ---------------------------------------------------------------------------

/// Once a session holds an instance, a later bind restores it verbatim. Moving
/// the global head between runs must not re-snapshot: the conversation comes
/// back talking to the card it already had, not to whatever the chain moved to.
#[test]
fn restart_restores_the_instance_not_the_head() {
    let f = fixture();
    run(&f);

    let who = id(&f.a);
    let original = {
        let repo = reopen(&f);
        instance_of(&repo, &who)
    };

    // The global head moves to a new name…
    {
        let repo = reopen(&f);
        move_head(&repo, &who, "改名之后");
        let head = card_apply::head_revision(&repo, &who).unwrap();
        assert!(
            head.version > original.base_version,
            "the head really moved"
        );
        assert_ne!(head.card, original.card, "and to different content");
    }

    // …and a fresh run restores the stored instance rather than re-taking it.
    run(&f);

    let repo = reopen(&f);
    let restored = instance_of(&repo, &who);
    assert_eq!(
        restored, original,
        "a restart restores the snapshot card and base version, not the head"
    );
    let head = card_apply::head_revision(&repo, &who).unwrap();
    assert_ne!(
        restored.card, head.card,
        "the instance stays put while the head has moved on"
    );
}

// ---------------------------------------------------------------------------
// An old session is backfilled from the head
// ---------------------------------------------------------------------------

/// A `character_states` row written before instances existed has NULL instance
/// columns. The bind must treat that as "never snapshotted" and backfill from
/// the current head, rather than erroring or leaving the session instance-less.
#[test]
fn an_old_session_is_backfilled_from_the_head() {
    let f = fixture();
    let who = id(&f.a);

    // Pre-create the row the way an old writer would: health and position only,
    // no instance. Seed the chain too, so the backfill has a head to copy.
    {
        let repo = reopen(&f);
        repo.save_character_state(
            &session(),
            &who,
            Some(&CharacterPosition::new("长安", "酒馆", "大厅")),
            Some(HealthStatus::Normal),
        )
        .expect("the old row is written");
        let authored = CardLibrary::load_dir(&f.cards)
            .unwrap()
            .get(&who)
            .unwrap()
            .card
            .clone();
        let now = SqliteCharacterMemoryRepository::card_revision_now_millis();
        card_apply::seed_baseline(&repo, &who, &authored, now).unwrap();
        assert!(
            repo.load_card_instance(&session(), &who).unwrap().is_none(),
            "the old row genuinely has no instance before the bind"
        );
    }

    run(&f);

    let repo = reopen(&f);
    let head = card_apply::head_revision(&repo, &who).unwrap();
    let instance = instance_of(&repo, &who);
    assert_eq!(
        instance.base_version, head.version,
        "the backfill snapshots the current head"
    );
    assert_eq!(instance.card, head.card, "with the head's content");
}

// ---------------------------------------------------------------------------
// A global edit does not move a bound instance
// ---------------------------------------------------------------------------

/// The decoupling itself: with a session bound, a global manual edit moves the
/// chain head and leaves the session's instance exactly where it was. This is
/// the stage-2 behavior switch; adopting such an edit is a later, explicit act.
#[test]
fn a_global_edit_does_not_move_the_instance() {
    let f = fixture();
    run(&f);

    let who = id(&f.a);
    let repo = reopen(&f);
    let before = instance_of(&repo, &who);

    move_head(&repo, &who, "另一个名字");

    let after = instance_of(&repo, &who);
    assert_eq!(
        after, before,
        "a global edit moves the head, not this session's instance"
    );
    let head = card_apply::head_revision(&repo, &who).unwrap();
    assert!(
        head.version > before.base_version,
        "and the head really did advance while the instance stood still"
    );
}
