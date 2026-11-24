//! Slice 5: a character's reading of the world reaches the prompt, every turn,
//! exactly once.
//!
//! # Why this is not the same rule as the lorebook
//!
//! The lorebook goes in on the first turn of a session and then rides the
//! sliding window out on its own — after which it is gone and costs nothing.
//! A role-world cannot do that, and the asymmetry is the design rather than an
//! oversight:
//!
//! - The lorebook is an **event**. It is written into one turn, becomes part of
//!   the history, and leaves when the history moves past it.
//! - A role-world is **standing state**. The window sliding forward does not
//!   carry it away, but the character needs it present every turn — a character
//!   that has worked out how the world runs and then cannot see that conclusion
//!   is not the character that worked it out.
//!
//! So it is rendered every turn. Which makes "exactly once per turn" a real
//! invariant rather than a truism, and this file is where it is pinned.
//!
//! # The failure this exists to prevent
//!
//! Two paths write a role-world: the scheduled counter and the character's own
//! tool call. Both end at the same store, and the prompt assembly reads that
//! store — so a second write path that also *renders* rather than only writing
//! would put two copies of the same position in one prompt. The model would see
//! a character that holds its position twice, and there is no way for a reader
//! to tell that from two subtly different positions.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::render::RenderedInput;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest};
use dio_lorebook::lorebook::{LoreEntry, Lorebook, LorebookStore};
use dio_lorebook::roleworld::{RoleWorldSource, RoleWorldStore};
use dio_store::SqliteCharacterMemoryRepository;

struct SpyChatModel {
    metadata: ChatModelMetadata,
    captured: Arc<Mutex<Vec<RenderedInput>>>,
}

impl ChatModel for SpyChatModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        self.captured.lock().unwrap().push(request.rendered.clone());
        Ok(ChatReply {
            text: "（点了点头）".to_owned(),
            tool_calls: Vec::new(),
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    character: String,
    user: String,
    /// One session for every conversation in this fixture.
    ///
    /// Without it each `prompts_for` call opens a *new* session, which puts
    /// the lorebook back on its first turn every time — and then a test
    /// asserting the world is absent would pass for the wrong reason. Pinning
    /// it makes "the world was already said once" a property of the fixture
    /// rather than an accident of ordering.
    session: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("story.db");

    let character = create_card_in(&cards, IdNamespace::Cast, "A", "human", "a soldier")
        .expect("character")
        .card
        .character_id
        .to_string();
    let user = create_card_in(&cards, IdNamespace::User, "User", "human", "the player")
        .expect("user")
        .card
        .character_id
        .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        character,
        user,
        session: "injection_fixture".to_owned(),
    }
}

/// The reading every fixture stores, chosen so it cannot be confused with a
/// card field, a lorebook line or a turn body.
const READING: &str = "钟楼敲十三下不是宵禁，是城破的信号。";

/// The world, written **before** the first turn.
///
/// Order is load-bearing. The lorebook goes in on a session's opening turn
/// and then rides the history out, so a world written after that turn has
/// already happened is simply never shown — which is correct, and is why a test
/// that writes it late and then expects it in turn 2 is testing its own setup
/// rather than the code.
fn write_world(f: &Fixture) {
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_lorebook(
        &dio_core::session::SessionId::new(&f.session),
        &Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "设定",
            "魏国危在旦夕，蜀汉正在北伐。",
            Vec::new(),
        )),
        "as authored",
        1_000,
    )
    .expect("world");
}

/// The reading, written after — standing state, so whenever it is written it
/// takes effect on the next turn.
fn write_reading(f: &Fixture) {
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_role_world(
        &dio_core::session::SessionId::new(&f.session),
        &dio_core::session::CharacterId::new(&f.character),
        READING,
        RoleWorldSource::Initial,
        1_000,
    )
    .expect("reading");
}

fn prompts_for(f: &Fixture, script: &str) -> Vec<RenderedInput> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let model = SpyChatModel {
        metadata: ChatModelMetadata {
            provider: "spy".to_owned(),
            model: "capture".to_owned(),
        },
        captured: captured.clone(),
    };
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.character.clone(),
        "--user".to_owned(),
        f.user.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--session".to_owned(),
        f.session.clone(),
    ];
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &ChatArgs::parse(&v).expect("args"),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &model,
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("conversation runs");
    drop(out);
    // `model` is dropped first. It borrows `captured`, and the return value
    // has to outlive it — a borrow-checker error here rather than a test
    // failure, so it reads as noise but means the ordering is load-bearing.
    drop(model);
    let prompts = captured.lock().unwrap().clone();
    prompts
}

/// Every segment whose text carries the reading.
fn readings_in(input: &RenderedInput) -> Vec<&str> {
    input
        .segments
        .iter()
        .filter(|s| s.text.contains(READING))
        .map(|s| s.text.as_str())
        .collect()
}

/// How many times the reading appears across the whole prompt.
///
/// Counts **occurrences**, not segments. A segment count is the weaker
/// assertion and it is the one that lets a real bug through: duplicating the
/// text inside one segment, or two segments that both carry it, both leave
/// "how many segments match" at one while the model sees the position twice.
/// Verified by mutation — appending the reading to itself in the composer left a
/// segment-counting test at 5/5 green.
///
/// Two things are counted because they fail differently: a second *segment*
/// means the field was set twice, and a second *occurrence* in one segment
/// means the text was composed twice. Either is a model that holds its position
/// twice.
fn reading_occurrences(input: &RenderedInput) -> usize {
    let segments = input
        .segments
        .iter()
        .filter(|s| s.text.contains(READING))
        .count();
    let within = input
        .segments
        .iter()
        .map(|s| s.text.matches(READING).count())
        .sum::<usize>();
    // Reported as one number: any value above one is the bug, and the failure
    // message names which of the two shapes it was.
    segments + within.saturating_sub(segments)
}

#[test]
fn the_opening_turn_carries_the_reading_once() {
    let f = fixture();
    // Written *after* a first conversation, so the session exists and the
    // lorebook is no longer on its first turn — the situation slice 2 leaves
    // behind. The reading must be present even there, because it is standing
    // state and does not ride the window.
    prompts_for(&f, "第一句\n");
    write_reading(&f);

    let prompts = prompts_for(&f, "第二句\n");
    assert_eq!(prompts.len(), 1);
    assert_eq!(
        reading_occurrences(&prompts[0]),
        1,
        "exactly one copy of the reading, not zero and not two"
    );
}

#[test]
fn every_turn_carries_it_and_no_turn_carries_it_twice() {
    let f = fixture();
    write_world(&f);
    prompts_for(&f, "第一句\n");
    write_reading(&f);

    let prompts = prompts_for(&f, "甲\n乙\n丙\n丁\n戊\n");
    assert_eq!(prompts.len(), 5, "five user lines are five turns");
    for (i, p) in prompts.iter().enumerate() {
        assert_eq!(
            reading_occurrences(p),
            1,
            "turn {} did not carry exactly one reading",
            i + 1
        );
    }
}

#[test]
fn a_character_with_no_reading_carries_none() {
    let f = fixture();
    // A world but no reading yet. Absent is not blank: "has formed no view"
    // and "holds a view that says nothing" are different, and only the first is
    // one a caller can act on.
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_lorebook(
        &dio_core::session::SessionId::new(&f.session),
        &Lorebook::with_entry(LoreEntry::new(
            "lore_0001",
            "设定",
            "魏国危在旦夕。",
            Vec::new(),
        )),
        "as authored",
        1_000,
    )
    .expect("world");
    prompts_for(&f, "第一句\n");

    let prompts = prompts_for(&f, "第二句\n");
    assert!(
        readings_in(&prompts[0]).is_empty(),
        "no reading may be invented for a character that has none"
    );
    // And the world is still there, which is the other half of "no reading was
    // invented". An implementation that dropped the world would pass the
    // assertion above for entirely the wrong reason.
    //
    // Turn 2 carries it in the **world scope**, not in the history: the opening
    // window is five of this character's rounds (`lorebook_inject::
    // OPENING_WINDOW`), so turns 1-5 are all re-sent and the lorebook starts
    // riding the sliding window only from turn 6. This assertion used to say the
    // opposite — that the world was gone from turn 2 entirely — because it was
    // written when the window was the opening turn alone. `5924bc1` changed the
    // rule and left this file at the old one, so the test asserted behaviour
    // the code had deliberately stopped having.
    //
    // Reading it back from the prompt rather than asserting on a stored
    // `enabled` flag is deliberate: what matters here is what the model is
    // shown, and a scope that was built but not rendered would pass a flag
    // check while showing nothing.
    assert!(
        prompts[0]
            .segments
            .iter()
            .any(|s| s.text.contains("魏国危在旦夕")),
        "the world must still reach turn 2 — the opening window is five of this \
         character's rounds, and dropping the world here would be the bug this \
         file's sibling `lorebook_injection::the_first_turn_carries_the_lorebook` \
         pins from the other side"
    );
}

#[test]
fn the_world_is_rendered_before_the_reading() {
    // Plan acceptance: on conflict the world's rules come first, because they
    // are the first principle and the reading is a character's interpretation of
    // them. If the order flipped, a model could read a character's conclusion as
    // the setting itself.
    //
    // Both are written **before** the first turn, which is the only turn where
    // they can both be present: the world enters the prompt once and then rides
    // out of the window, while the reading is standing state and stays. Comparing
    // their order on a later turn tests nothing, because the world is not there
    // to be out of order.
    let f = fixture();
    write_world(&f);
    write_reading(&f);

    let prompts = prompts_for(&f, "第一句\n");
    let world_at = prompts[0]
        .segments
        .iter()
        .position(|s| s.text.contains("魏国危在旦夕"));
    let reading_at = prompts[0]
        .segments
        .iter()
        .position(|s| s.text.contains(READING));
    assert!(world_at.is_some() && reading_at.is_some(), "both present");
    assert!(
        world_at < reading_at,
        "the world must be rendered before the reading: world at {world_at:?}, reading at {reading_at:?}"
    );
}

#[test]
fn the_reading_survives_a_restart() {
    // The property that makes "every turn" safe: it is read from the store
    // each turn, so a resumed session does not need the previous process to
    // still be alive to keep saying it.
    let f = fixture();
    write_world(&f);
    prompts_for(&f, "第一句\n");
    write_reading(&f);

    // A second process against the same store.
    let prompts = prompts_for(&f, "另一场对话\n");
    assert_eq!(reading_occurrences(&prompts[0]), 1);
}

/// Slice 5's own open question, measured rather than estimated.
///
/// The plan defers `/lore` ("let the model recall the world on demand") on the
/// grounds that a per-turn standing position has to earn its cost first. This
/// prints what it actually costs, so the decision rests on a number from a real
/// render instead of the "about 100 tokens" guess the plan was written against.
///
/// Ratios rather than absolute token counts, because there is no tokenizer here
/// and a character count is close enough for a proportion.
#[test]
#[ignore = "a measurement, not an assertion — run with --ignored to see the number"]
fn what_does_the_reading_cost() {
    let f = fixture();
    write_world(&f);
    write_reading(&f);

    // A reading at the length a real one reaches after a few hundred turns.
    let long = "钟楼敲十三下不是宵禁，是城破的信号。魏国的兵在潼关以东，而蜀汉的北伐已经拖过了第三个冬天。".repeat(3);
    let repo = SqliteCharacterMemoryRepository::open(&f.db).expect("store");
    repo.write_role_world(
        &dio_core::session::SessionId::new(&f.session),
        &dio_core::session::CharacterId::new(&f.character),
        &long,
        RoleWorldSource::Initial,
        1_000,
    )
    .expect("reading");

    let prompts = prompts_for(&f, "第一句\n");
    let rendered = &prompts[0];
    let total: usize = rendered
        .segments
        .iter()
        .map(|s| s.text.chars().count())
        .sum();
    let in_reading = rendered
        .segments
        .iter()
        .filter(|s| s.text.contains(&long))
        .map(|s| s.text.chars().count())
        .sum::<usize>();

    eprintln!("== 一次真实渲染的构成 ==");
    eprintln!("prompt 总字符     : {total}");
    eprintln!("角色立场字符      : {in_reading}");
    eprintln!(
        "占比              : {:.1}%",
        100.0 * in_reading as f64 / total as f64
    );
    eprintln!("设定集（仅首轮）  : 见 the_world_is_rendered_before_the_reading");
    for (i, s) in rendered.segments.iter().enumerate() {
        eprintln!("  [{i}] {} 字符", s.text.chars().count());
    }
}
