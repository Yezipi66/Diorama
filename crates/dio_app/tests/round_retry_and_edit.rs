//! `/retry` and `/edit` act on a **round** — the user's line plus every
//! character reply the director drove out of it.
//!
//! # What the owner ruled
//!
//! ```text
//! # user_turn = 10; CharacterA_turn = 8; CharacterB_turn = 8
//! User ： 你怎么样了？
//! 苏晚：我没事...（捂住伤口，强忍着疼痛）
//! 角色B：哼！还逞强呢，看你那眉头皱成什么样了？
//!
//! # User_turn = 11; Character_turn = 9; CharacterB_turn = 8
//! # 用户觉得不满意这个回答，于是用 /retry
//!
//! User：/retry
//! # 于是 User_turn = 10; CharacterA_turn = 8; CharacterB_turn = 8
//! User ： 你怎么样了？ # 此句是自动发送
//! 苏晚：好疼...不过已经没事了。
//! # User_turn = 11; Character_turn = 9; CharacterB_turn = 8，因为角色B没说话
//! ```
//!
//! Four things follow from it, and each is pinned here:
//!
//! 1. **The whole round is undone**, not just the user's sentence. The
//!    character's answers go with it.
//! 2. **The user's line stays where it was.** It is rewritten in place, not
//!    appended to the end of the transcript.
//! 3. **The story does not gain a round.** The redone round is the same
//!    round, at the same number.
//! 4. **The queue is told.** The work that rested on that round is
//!    superseded and re-queued against the new version.
//!
//! # What is *not* here, and why
//!
//! - **Whether the second character speaks.** That is the director's decay
//!   mechanism, not a rule: every round's first character is always picked,
//!   and each further one is picked with a decaying probability. A test that
//!   asserted "B does not speak" would be a test of a coin flip.
//! - **The world's state and the memories.** The owner ruled that facts
//!   which already happened are not automatically taken back — the cost of
//!   un-writing a memory (a character forgetting something that happened) is
//!   higher than the cost of leaving it. Only the queued work that has not
//!   happened yet is cheap to remove, and that is what is removed.
//!
//! # How the round is found
//!
//! Two cases, and the file has one test for each:
//!
//! - **A**: the user's last line was never answered. The
//!   `unanswered_user_turns` marker names it, and the round is that line
//!   alone.
//! - **B**: the last round *was* answered, and the user is unhappy with it.
//!   The round is the last group with a reply in it.

use std::path::PathBuf;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, ChatArgs, PipedLines};
use dio_core::memory::SourceType;
use dio_core::transcript::{NewTurn, TranscriptStore};

/// The queue file this world's own process would open (#53).
///
/// One file per world under `<store stem>.jobs/`. Before #53 it was one shared
/// `<store stem>.jobs.db`, and these tests built that name directly — which
/// after the redesign pointed at a file the runtime never touches, so the
/// supersede assertions failed for a reason unrelated to what they guard.
fn jobs_path(f: &Fixture) -> std::path::PathBuf {
    f.db.parent()
        .expect("store has a parent")
        .join("memory.jobs")
        .join("story_00000001.db")
}

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    hero: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");

    let hero = create_card_in(
        &cards,
        IdNamespace::Cast,
        "Ling",
        "human",
        "keeps a lighthouse nobody has visited in years",
    )
    .expect("cast card");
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
        hero: hero.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

fn parsed(f: &Fixture) -> ChatArgs {
    let v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        f.hero.clone(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    ChatArgs::parse(&v).expect("arguments parse")
}

/// Play `script` through a whole session; returns the output.
fn play(f: &Fixture, script: &str) -> String {
    play_with(f, script, dio_llm::StubChatMode::Healthy)
}

/// Play `script` against a model in `mode`; returns the output.
///
/// The mode is what makes the *unanswered* case reachable: a healthy stub
/// always answers, and a line that was answered is no longer the line
/// nobody is waiting for.
fn play_with(f: &Fixture, script: &str, mode: dio_llm::StubChatMode) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &parsed(f),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::with_mode(mode),
        "stub://offline",
        None::<dio_llm::StubWriteModel>,
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

/// Play `script` with a writer lane attached: the queue opens with the writer,
/// which is what makes the restart-settlement path reachable in tests.
fn play_with_writer(f: &Fixture, script: &str) -> String {
    let mut out: Vec<u8> = Vec::new();
    run_chat_extracting(
        &parsed(f),
        &dio_app::config::Settings::default(),
        &mut PipedLines::new(script.as_bytes()),
        &mut out,
        &dio_llm::StubChatModel::with_mode(dio_llm::StubChatMode::Healthy),
        "stub://offline",
        Some(dio_llm::StubWriteModel::new()),
    )
    .expect("the conversation runs");
    String::from_utf8(out).expect("output is utf-8")
}

fn reopen(f: &Fixture) -> dio_store::SqliteCharacterMemoryRepository {
    dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("the store reopens")
}

/// Every row of the session, oldest first, with what superseded it.
///
/// `recent_turns` 自 2026-10-22 起只回「现在这一版」（过滤被取代的行，
/// 问题 4）；这组测试要**全量**（旧行的 `superseded_by` 正是断言对象），
/// 所以走 `turns_before` —— 不按版本过滤的读法。LIMIT 用 i64 上界而不是
/// `u64::MAX`（绑定参数会溢出 i64）。
fn rows(f: &Fixture) -> Vec<(String, String, String, String)> {
    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    let Some(session) = sessions.first() else {
        return Vec::new();
    };
    store
        .turns_before(session, i64::MAX as u64, 100)
        .expect("turns read")
        .iter()
        .map(|t| {
            (
                t.id.as_str().to_string(),
                t.kind.as_token().to_string(),
                t.superseded_by.clone(),
                t.body.clone(),
            )
        })
        .collect()
}

/// What the window would show: the turns that are still current.
fn visible(f: &Fixture) -> Vec<String> {
    rows(f)
        .into_iter()
        .filter(|(_, _, superseded, _)| superseded.is_empty())
        .map(|(_, _, _, body)| body)
        .collect()
}

fn round_index(f: &Fixture) -> u32 {
    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    let session = sessions.first().expect("a session");
    store
        .current_round_index(session)
        .expect("the round index reads")
}

/// How many rounds the story is folded into.
fn group_count(f: &Fixture) -> usize {
    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    let session = sessions.first().expect("a session");
    store.turn_groups(session, 50).expect("groups").len()
}

/// The round number of the last group.
fn last_group_round(f: &Fixture) -> u32 {
    let store = reopen(f);
    let sessions = store.sessions().expect("sessions read");
    let session = sessions.first().expect("a session");
    store
        .turn_groups(session, 50)
        .expect("groups")
        .last()
        .map(|g| g.round_index)
        .expect("a group")
}

// ---------------------------------------------------------------------------
// Case B: the round was answered, and the user is unhappy with it.
// ---------------------------------------------------------------------------

#[test]
fn a_retry_withdraws_the_whole_round_it_acts_on() {
    // The character's answer goes with the round. The owner's example: the
    // user re-asks, and the old answer is not what the world holds any more.
    //
    //  The round is spoken **again** right away — that is the whole point of
    //  a retry — so the story holds a new answer, and the old one is history.
    let f = fixture();
    play(&f, "你怎么样了？\n/retry\n/quit\n");

    let visible = visible(&f);
    assert_eq!(
        visible.len(),
        2,
        "the user's line and the new answer: {visible:?}"
    );
    assert!(
        visible[0].starts_with("你怎么样了？"),
        "the user's line is what the round is: {visible:?}"
    );
    assert!(
        !visible[1].is_empty(),
        "the round was spoken again: {visible:?}"
    );
}

#[test]
fn a_retry_is_answered_right_away() {
    // The owner's definition of the redo: "此句是自动发送，随后苏晚重新回答"
    // — the line is sent again, and then the character answers it.
    //
    //  A retry that only *withdrew* the round would leave the rewritten line
    //  hanging: the next thing the user typed would become a new round, and
    //  the line the user re-asked would never be answered.
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry\n/quit\n");

    //  The character spoke **after** the retry said it had re-sent the round.
    let after_retry = out.split("已重发这一轮。").nth(1).expect("the retry ran");
    assert!(
        after_retry.contains("@turn "),
        "a character answered the re-sent line: {after_retry}"
    );
    assert!(
        after_retry.contains("[Ling]"),
        "and it was the character on stage: {after_retry}"
    );

    //  And the answer is a **new** row — the withdrawn one is history.
    let rows = rows(&f);
    let turns: Vec<&str> = rows
        .iter()
        .filter_map(|(id, kind, superseded, _)| {
            (kind == "CharacterMessage" && superseded.is_empty()).then_some(id.as_str())
        })
        .collect();
    assert_eq!(turns.len(), 1, "exactly one current answer: {rows:?}");
    let new_turn = turns[0];
    assert!(
        after_retry.contains(new_turn),
        "the answer on screen is the current one: {after_retry}"
    );
}

/// The answer is to the **line**, not to the command.
///
/// This is the core of the redo: `/retry` re-sends the user's line, and the
/// character answers *that line*. The stub echoes the last user input it
/// heard, so the echo is the proof — if the code answered the command, the
/// echo would say 「/retry」; if it answered the old line, the echo would say
/// the old words.
///
/// Without this, "a character spoke after the retry" is satisfied by a
/// character answering anything at all.
#[test]
fn a_retry_is_answered_with_the_line_and_not_with_the_command() {
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry\n/quit\n");

    let after_retry = out.split("已重发这一轮。").nth(1).expect("the retry ran");

    assert!(
        after_retry.contains("最后一句用户输入是「你怎么样了？」"),
        "the character answered the re-sent line, not the command: {after_retry}"
    );
    assert!(
        !after_retry.contains("最后一句用户输入是「/retry」"),
        "the command itself is never what gets answered: {after_retry}"
    );
}

/// The same proof for the other command: `/edit` answers the **new** words.
///
/// The rewritten line is what the story holds, so the answer has to be about
/// the new words. Answering the old ones would leave the story holding one
/// question and answering another.
#[test]
fn an_edit_is_answered_with_the_rewritten_line() {
    let f = fixture();
    let out = play(
        &f,
        "你怎么样了？\n/edit 苏晚，你怎么样了，可别强撑着。\n/quit\n",
    );

    let after_edit = out.split("已改写这一轮。").nth(1).expect("the edit ran");

    assert!(
        after_edit.contains("最后一句用户输入是「苏晚，你怎么样了，可别强撑着。」"),
        "the character answered the rewritten line: {after_edit}"
    );
    assert!(
        !after_edit.contains("最后一句用户输入是「你怎么样了？」"),
        "the old words are not what got answered: {after_edit}"
    );
}

#[test]
fn a_withdrawn_reply_is_kept_on_disk_and_marked_as_retracted() {
    // The row stays: a memory's `source_excerpt` quotes it, and the
    // transcript is the evidence of what was said. The marker says *why* it
    // is not current — and it is a marker, not a turn id, so it must never
    // reach a dependency list.
    //
    //  The round is spoken again after the withdrawal, so there are **two**
    //  answers on disk: the withdrawn one and the new one. Only the
    //  withdrawn one carries the marker.
    let f = fixture();
    play(&f, "你怎么样了？\n/retry\n/quit\n");

    let rows = rows(&f);
    let replies: Vec<_> = rows
        .iter()
        .filter(|(_, kind, _, _)| kind == "CharacterMessage")
        .collect();
    assert_eq!(replies.len(), 2, "both answers are on disk: {rows:?}");
    let withdrawn: Vec<_> = replies
        .iter()
        .filter(|(_, _, superseded, _)| !superseded.is_empty())
        .collect();
    assert_eq!(
        withdrawn.len(),
        1,
        "exactly one answer was withdrawn: {rows:?}"
    );
    assert_eq!(
        withdrawn[0].2,
        dio_app::chat::RETRACTED_MARKER,
        "the answer is marked as withdrawn with the round: {rows:?}"
    );
    //  And the new answer is current — the round was spoken again.
    assert!(
        replies
            .iter()
            .any(|(_, _, superseded, _)| superseded.is_empty()),
        "the round was spoken again: {rows:?}"
    );
}

#[test]
fn a_retry_keeps_the_users_line_where_it_was() {
    // Not appended to the end. A line that jumps to the end of the
    // transcript is a different line, and the round it belonged to would then
    // have two user lines.
    let f = fixture();
    play(&f, "第一句\n第二句\n/retry\n/quit\n");

    let rows = rows(&f);
    let user_lines: Vec<_> = rows
        .iter()
        .filter(|(_, kind, _, _)| kind == "UserMessage")
        .collect();

    //  Three user rows: the first line, the **replacement** (which took the
    //  position the second line held), and the original — parked at the end
    //  as history, because a superseded row is not a live position any more.
    assert_eq!(
        user_lines.len(),
        3,
        "the first line, the replacement, and the original: {rows:?}"
    );
    assert_eq!(
        user_lines[1].2, "",
        "the replacement is the current line: {rows:?}"
    );
    assert_eq!(
        user_lines[2].2, user_lines[1].0,
        "the original points at its replacement: {rows:?}"
    );
    assert_eq!(
        user_lines[1].3, user_lines[2].3,
        "the replacement says what the original said — a retry changes the \
         answer, not the question: {rows:?}"
    );
}

#[test]
fn a_retry_does_not_add_a_round_to_the_story() {
    // The redone round is the *same* round. The story does not grow a round
    // because the user asked again, and the round it is on is the one it was
    // on before the round was answered.
    let f = fixture();
    play(&f, "第一句\n第二句\n/retry\n/quit\n");

    let groups = group_count(&f);
    assert_eq!(
        groups, 2,
        "two rounds were spoken and the redo did not add a third"
    );
    assert_eq!(
        last_group_round(&f),
        2,
        "the redone round keeps the number it had"
    );
}

#[test]
fn a_retry_leaves_the_round_count_where_it_was() {
    // The store counts the rounds by the user's lines that are still
    // current, so a round that was redone — one line replaced by its new
    // version — is still one round. The count must not move: a story where
    // the user re-asked has not gained a round.
    let f = fixture();
    play(&f, "第一句\n第二句\n/quit\n");
    let before = round_index(&f);

    play(&f, "/retry\n/quit\n");
    let after = round_index(&f);

    assert_eq!(
        before, after,
        "the redo did not move the round count: {before} -> {after}"
    );
}

#[test]
fn an_edit_rewrites_the_users_line_in_place() {
    // Same move as a retry, with different words. The line stays in its
    // position — the round it belongs to keeps its place in the story.
    let f = fixture();
    play(
        &f,
        "第一句\n第二句\n/edit 苏晚，你怎么样了，可别强撑着。\n/quit\n",
    );

    let rows = rows(&f);
    let visible = visible(&f);
    //  The script spoke two lines, so the story holds the first round (the
    //  first line and its answer) and the redone second round — whose answer
    //  was withdrawn and then spoken again, so the round now holds the
    //  rewritten line and a new answer.
    assert_eq!(
        visible.len(),
        4,
        "the first round and the rewritten round: {visible:?}"
    );
    assert_eq!(
        visible[2], "苏晚，你怎么样了，可别强撑着。",
        "the new words are what the story holds: {visible:?}"
    );
    assert!(
        !visible.iter().any(|body| body == "第二句"),
        "the old words are not the conversation any more: {visible:?}"
    );
    //  And the round was spoken again — the rewritten line has an answer
    //  beside it now.
    assert!(
        !visible[3].is_empty(),
        "the rewritten round was answered: {visible:?}"
    );

    // And the rewritten line is where the old one was: the row that carries
    // the new words sits at the position the old one held, and the old one
    // is parked as history.
    let rewritten = rows
        .iter()
        .find(|(_, _, _, body)| body == "苏晚，你怎么样了，可别强撑着。")
        .expect("the rewritten line");
    let original = rows
        .iter()
        .find(|(_, _, _, body)| body == "第二句")
        .expect("the original line");
    assert_eq!(rewritten.2, "", "the rewritten line is current: {rows:?}");
    assert_eq!(
        original.2, rewritten.0,
        "the original points at its replacement: {rows:?}"
    );
}

#[test]
fn an_edit_withdraws_the_whole_round_it_acts_on() {
    // The character's answer goes with the round, exactly as in a retry.
    let f = fixture();
    play(&f, "第一句\n第二句\n/edit 换个说法\n/quit\n");

    let visible = visible(&f);
    //  The first round is untouched; the second round's answer went with the
    //  round — and the round was spoken again, so the rewritten line has a
    //  new answer beside it.
    assert_eq!(
        visible.len(),
        4,
        "the first round and the rewritten round — the old answer went with \
         the round and a new one took its place: {visible:?}"
    );
    assert_eq!(
        visible[2], "换个说法",
        "the rewritten line is what the round is: {visible:?}"
    );
}

#[test]
fn an_edit_does_not_add_a_round_to_the_story() {
    let f = fixture();
    play(&f, "第一句\n第二句\n/edit 换个说法\n/quit\n");

    assert_eq!(group_count(&f), 2, "the redo did not add a third round");
    assert_eq!(last_group_round(&f), 2, "the redone round keeps its number");
}

// ---------------------------------------------------------------------------
// The two commands are the same move.
// ---------------------------------------------------------------------------

#[test]
fn a_retry_and_an_edit_leave_the_same_story_behind() {
    // The owner's ruling: the two scenarios come out the same, and only the
    // user's words differ. So: same rounds, same shape, and the only
    // difference is the text of the user's line.
    let retry = fixture();
    play(&retry, "第一句\n第二句\n/retry\n/quit\n");

    let edit = fixture();
    play(&edit, "第一句\n第二句\n/edit 第二句\n/quit\n");

    let retry_rows = rows(&retry);
    let edit_rows = rows(&edit);
    assert_eq!(
        retry_rows.len(),
        edit_rows.len(),
        "the same number of rows: {retry_rows:?} against {edit_rows:?}"
    );
    assert_eq!(
        group_count(&retry),
        group_count(&edit),
        "the same number of rounds"
    );
    assert_eq!(
        round_index(&retry),
        round_index(&edit),
        "the same round count"
    );
    for (a, b) in retry_rows.iter().zip(edit_rows.iter()) {
        assert_eq!(
            a.1, b.1,
            "the same kinds: {retry_rows:?} against {edit_rows:?}"
        );
        assert_eq!(
            a.2.is_empty(),
            b.2.is_empty(),
            "the same rows are current: {retry_rows:?} against {edit_rows:?}"
        );
    }
}

#[test]
fn a_retry_with_an_argument_is_refused_and_points_at_edit() {
    // `/retry <text>` used to duplicate `/edit <text>` exactly. Two commands
    // for one action is one command too many, and the argument form was the
    // confusing one: it looked like a third way to say something, when it was
    // a way to *change* something.
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry 换个说法\n/quit\n");

    assert!(
        out.contains("/edit"),
        "the refusal did not say what to use instead: {out}"
    );
    let visible = visible(&f);
    assert_eq!(visible.len(), 2, "nothing was rewritten: {visible:?}");
}

// ---------------------------------------------------------------------------
// Case A: the round was never answered.
// ---------------------------------------------------------------------------

#[test]
fn a_retry_after_a_failure_acts_on_the_line_nobody_answered() {
    // The model's answer went back with the round, so the user's line is the
    // round by itself — and the retry puts it back in place and has it
    // answered again.
    let f = fixture();
    play(&f, "hello?\n/retry\n/quit\n");

    let visible = visible(&f);
    assert_eq!(
        visible.len(),
        2,
        "the line and the answer it was given this time: {visible:?}"
    );
    assert!(
        visible[0].starts_with("hello?"),
        "the line that was asked is the line that is there: {visible:?}"
    );
    //  The new answer is *not* the withdrawn one — the withdrawn answer is
    //  history, and the round was spoken again.
    let rows = rows(&f);
    let current_answers = rows
        .iter()
        .filter(|(_, kind, superseded, _)| kind == "CharacterMessage" && superseded.is_empty())
        .count();
    assert_eq!(
        current_answers, 1,
        "the round was answered exactly once more: {rows:?}"
    );
}

/// The real path to the "nobody answered" round: the model **failed**.
///
/// The refusal branch in `latest_round` is a guard against the marker and
/// the record disagreeing — it is *not* the "the director chose nobody" case.
/// This test walks the path that actually produces an unanswered line: the
/// transport fails, so nothing comes back and the marker stays. The `/retry`
/// must then find that round (the marker branch) and redo it — not refuse.
///
/// The refusal branch is reached only by an inconsistent state, which
/// `a_retry_refuses_when_the_newest_line_was_never_answered` builds on
/// purpose (it clears the marker by hand).
#[test]
fn a_retry_after_a_transport_failure_finds_the_unanswered_line() {
    let f = fixture();
    let out = play_with(
        &f,
        "hello?\n/retry\n/quit\n",
        dio_llm::StubChatMode::Transport,
    );

    assert!(
        !out.contains("没有回答可以撤回"),
        "the round was found, not refused: {out}"
    );
    assert!(
        out.contains("已重发这一轮。"),
        "the retry acted on the line nobody answered: {out}"
    );

    //  The line is still there, still the user's, and still the only one.
    let visible = visible(&f);
    assert_eq!(
        visible.len(),
        1,
        "the line was rewritten in place, not appended: {visible:?}"
    );
    assert!(
        visible[0].starts_with("hello?"),
        "the line that was asked is the line that is there: {visible:?}"
    );
}

#[test]
fn a_second_retry_acts_on_the_round_the_first_one_redid() {
    // The round was redone and spoken again, so it has an answer now. The
    // marker names the rewritten line until a character answers it, and the
    // second `/retry` must find the round the first one redid — not the
    // round before it.
    //
    // Without the marker being set on the rewritten line, the second retry
    // would walk back to the previous round and undo *that* one instead.
    let f = fixture();
    play(&f, "第一句\n第二句\n/retry\n/quit\n");

    let rows_before = rows(&f);
    let visible_before = visible(&f);
    //  The first round (line + answer) and the redone second round, whose
    //  answer was withdrawn with it and then spoken again.
    assert_eq!(
        visible_before.len(),
        4,
        "the first round and the redone one: {visible_before:?}"
    );

    play(&f, "/retry\n/quit\n");

    let rows_after = rows(&f);
    let visible_after = visible(&f);
    assert_eq!(
        visible_after.len(),
        4,
        "the second retry redid the same round: {visible_after:?}"
    );
    // The first round was never touched by either retry.
    assert!(
        visible_after[0].starts_with("第一句"),
        "the first round is untouched: {visible_after:?}"
    );
    assert!(
        rows_after.len() > rows_before.len(),
        "the second retry rewrote the line again: {rows_after:?}"
    );
}

#[test]
fn a_retry_refuses_when_the_newest_line_was_never_answered() {
    // The newest user line has no answer, and the marker does not name it.
    //
    //  This is an **inconsistent state**, built here on purpose: the marker
    //  is written when the line is recorded and cleared when a character
    //  answers it, so "no answer and no marker" does not happen on its own.
    //  The real "nobody answered" path is the model failing — see
    //  `a_retry_after_a_transport_failure_finds_the_unanswered_line`, which
    //  walks it and finds the round through the marker.
    //
    //  The old rule was "the last group **with replies**", which walked
    //  backwards past that line and rewrote an **earlier** round — leaving the
    //  newer line in front of the rewritten one, and the story's order
    //  broken. A redo always targets the newest line, so this is refused.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = dio_store::SqliteCharacterMemoryRepository::open(dir.path().join("memory.db"))
        .expect("the store opens");
    let session = dio_core::session::SessionId::new("story_00000001");
    let user = dio_core::session::CharacterId::new("user_00000001");
    let hero = dio_core::session::CharacterId::new("char_00000001");

    //  The first round: a question and its answer.
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            user.clone(),
            SourceType::UserMessage,
            "第一句",
        )
        .expect("a valid turn"),
    )
    .expect("appended");
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            hero.clone(),
            SourceType::CharacterMessage,
            "第一句的回答",
        )
        .expect("a valid turn"),
    )
    .expect("appended");

    //  The second round: a question nobody answered.
    let unanswered = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                user.clone(),
                SourceType::UserMessage,
                "第二句",
            )
            .expect("a valid turn"),
        )
        .expect("appended");
    repo.remember_unanswered_user_turn(&session, &unanswered)
        .expect("the marker is written");
    //  The marker is then cleared — which is what happens when a character
    //  answers. Here it means the same thing the rule cares about: the
    //  marker does not name the newest line.
    repo.clear_unanswered_user_turn(&session)
        .expect("the marker is cleared");

    let before = repo
        .recent_turns(&session, 100)
        .expect("turns read")
        .iter()
        .map(|t| {
            (
                t.id.as_str().to_string(),
                t.superseded_by.clone(),
                t.body.clone(),
            )
        })
        .collect::<Vec<_>>();

    //  The lookup refuses, and says why.
    let lookup = dio_app::chat::latest_round(&repo, &session).expect("the lookup reads");
    match lookup {
        dio_app::chat::RoundLookup::Refused(why) => {
            assert!(
                why.contains("没有被回答"),
                "the refusal says the newest line has no answer: {why}"
            );
            assert!(
                why.contains("没有改写任何东西"),
                "the refusal says nothing was changed: {why}"
            );
        }
        other => panic!("the redo must be refused, not answered: {other:?}"),
    }

    //  And nothing changed.
    let after = repo
        .recent_turns(&session, 100)
        .expect("turns read")
        .iter()
        .map(|t| {
            (
                t.id.as_str().to_string(),
                t.superseded_by.clone(),
                t.body.clone(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        before, after,
        "the refused redo changed nothing: {before:?} against {after:?}"
    );
}

#[test]
fn a_retry_acts_on_the_newest_round_even_when_the_marker_names_an_older_line() {
    // The marker is cleared the moment a character answers. So a marker that
    // still points at an **older** line means that line never got an answer
    // — and the user has since said something else, which *did*.
    //
    //  The marker does not get to say which line a redo may touch: a redo
    //  targets the newest line. Rewriting the older one would leave the
    //  newer line in front of the rewritten text, and the story would read
    //  backwards.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = dio_store::SqliteCharacterMemoryRepository::open(dir.path().join("memory.db"))
        .expect("the store opens");
    let session = dio_core::session::SessionId::new("story_00000001");
    let user = dio_core::session::CharacterId::new("user_00000001");
    let hero = dio_core::session::CharacterId::new("char_00000001");

    //  The first line: nobody answered it, so the marker names it.
    let first = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                user.clone(),
                SourceType::UserMessage,
                "第一句",
            )
            .expect("a valid turn"),
        )
        .expect("appended");
    repo.remember_unanswered_user_turn(&session, &first)
        .expect("the marker is written");

    //  The second line: it *was* answered.
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            user.clone(),
            SourceType::UserMessage,
            "第二句",
        )
        .expect("a valid turn"),
    )
    .expect("appended");
    repo.append_turn(
        NewTurn::new(
            session.clone(),
            hero.clone(),
            SourceType::CharacterMessage,
            "第二句的回答",
        )
        .expect("a valid turn"),
    )
    .expect("appended");

    let lookup = dio_app::chat::latest_round(&repo, &session).expect("the lookup reads");
    match lookup {
        dio_app::chat::RoundLookup::Found(round) => {
            let body = repo
                .turn(&dio_core::transcript::TurnId::new(
                    round
                        .user_turn_id
                        .clone()
                        .expect("the round has a user line"),
                ))
                .expect("the line reads")
                .body;
            assert_eq!(
                body, "第二句",
                "the redo must act on the newest line, not the marked one"
            );
        }
        other => panic!("the newest round must be found: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// The queue.
// ---------------------------------------------------------------------------

#[test]
fn a_retry_says_the_conversation_was_rewritten_when_the_queue_cannot_be_told() {
    // The queue is **another database**, so it cannot share the redo's
    // transaction: the conversation is rewritten first, and the queue is
    // told afterwards.
    //
    //  When the queue cannot be told, the message must say *that* — not
    //  "the rewrite failed". The rewrite did happen: the user's line really
    //  was replaced, and the round really is about to be spoken again. What
    //  is broken is the background work that rested on the old text.
    //
    //  The failure is made by putting a **directory** where the queue file
    //  belongs: SQLite cannot open a directory as a database.
    let f = fixture();
    play(&f, "你怎么样了？\n/quit\n");

    //  The queue path the redo will look for: the store's path with its
    //  extension swapped, beside the store.
    let queue_path = jobs_path(&f);
    std::fs::create_dir_all(&queue_path).expect("the queue path is a directory");

    let out = play(&f, "/retry\n/quit\n");

    assert!(
        out.contains("对话已改写"),
        "the message says the conversation was rewritten: {out}"
    );
    assert!(
        out.contains("后台任务") && out.contains("没能作废"),
        "the message says the background work was stranded: {out}"
    );
    assert!(
        !out.contains("重发失败"),
        "the rewrite did NOT fail, and the message must not say it did: {out}"
    );

    //  And the conversation really was rewritten: the round holds the
    //  original words and a fresh answer.
    let visible = visible(&f);
    assert_eq!(
        visible.len(),
        2,
        "the line and the answer it was given this time: {visible:?}"
    );
    assert!(
        visible[0].starts_with("你怎么样了？"),
        "the user's line is still where it was: {visible:?}"
    );
}

#[test]
fn a_retry_supersedes_the_queued_work_that_rested_on_the_round() {
    // #81.3 的裁定：重跑的显示版先当「待定稿」——旧任务作废（superseded），
    // 但**不立刻**按新版本重排；用户带着下一句继续后，由正常触发路径重新提交。
    let f = fixture();
    play(&f, "你怎么样了？\n/quit\n");

    // The queue the runtime uses: beside the store, named after it.
    let queue_path = jobs_path(&f);
    let mut queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: queue_path.clone(),
        ..Default::default()
    })
    .expect("the queue opens");

    // A settlement that read this round.
    let round_turn_ids: Vec<String> = rows(&f)
        .iter()
        .filter(|(_, _, superseded, _)| superseded.is_empty())
        .map(|(id, _, _, _)| id.clone())
        .collect();
    assert_eq!(round_turn_ids.len(), 2, "the user's line and the answer");
    let payload = serde_json::json!({
        "session_id": "story_00000001",
        "characters": [],
        "transcript": [],
        dio_bg_queue::TURN_DEPENDENCY_FIELD: round_turn_ids,
    });
    let job = queue
        .submit(dio_bg_queue::JobKind::StateLlm, payload, None)
        .expect("the job is queued");

    // The user redoes the round.
    play(&f, "/retry\n/quit\n");

    let queue = dio_bg_queue::Queue::open_without_recovery(dio_bg_queue::QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("the queue opens");
    let status = queue
        .job_by_id(&job)
        .expect("the row reads")
        .expect("the row is there")
        .status;
    assert_eq!(
        status,
        dio_bg_queue::JobStatus::Superseded,
        "the work that rested on the redone round must not run"
    );
}

#[test]
fn a_retry_defers_the_replacement_and_never_marks_the_queue() {
    // #81.3：重跑的显示版先当「待定稿」。旧任务作废，但**不立刻**按新版本重排
    // —— 用户带着下一句继续后，由正常触发路径重新提交。
    //
    // The marker is not a turn id. It used to reach the dependency list when
    // the replacement was re-queued eagerly; with the deferral there is no
    // replacement at retry time, and the loop below still guards every job
    // the queue holds: no retraction marker may name a row the store never
    // minted.
    let f = fixture();
    play(&f, "你怎么样了？\n/quit\n");

    let queue_path = jobs_path(&f);
    let mut queue = dio_bg_queue::Queue::open(dio_bg_queue::QueueConfig {
        db_path: queue_path.clone(),
        ..Default::default()
    })
    .expect("the queue opens");

    let round_turn_ids: Vec<String> = rows(&f)
        .iter()
        .filter(|(_, _, superseded, _)| superseded.is_empty())
        .map(|(id, _, _, _)| id.clone())
        .collect();
    let payload = serde_json::json!({
        "session_id": "story_00000001",
        "characters": [],
        "transcript": [],
        dio_bg_queue::TURN_DEPENDENCY_FIELD: round_turn_ids,
    });
    queue
        .submit(dio_bg_queue::JobKind::StateLlm, payload, None)
        .expect("the job is queued");

    play(&f, "/retry\n/quit\n");

    let queue = dio_bg_queue::Queue::open_without_recovery(dio_bg_queue::QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("the queue opens");
    let jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLlm, 10)
        .expect("the jobs read");
    assert!(
        jobs.iter().all(|job| job.status != dio_bg_queue::JobStatus::Pending),
        "a retry must not re-queue against the new version right away: {:?}",
        jobs.iter().map(|j| (j.id.clone(), j.status.clone())).collect::<Vec<_>>(),
    );
    for job in &jobs {
        let depends = dio_bg_queue::dependencies_of(&job.payload);
        assert!(
            !depends.contains(&dio_app::chat::RETRACTED_MARKER.to_string()),
            "the marker reached the dependency list: {depends:?}"
        );
        for id in &depends {
            assert!(
                !id.starts_with("retracted")
                    && !id.starts_with("deleted")
                    && !id.starts_with("regenerated"),
                "a marker reached the dependency list: {depends:?}"
            );
        }
    }
}

#[test]
fn a_deferred_settlement_is_paid_on_the_next_startup() {
    // #81.3 的另一半：重跑把显示版留在「待定稿」，用户没带着下一句继续就
    // 关掉应用。下次打开同一世界时，当前显示版被当定稿补结算 —— 标记是
    // 这个承诺的持久形态，重启后还看得见，结算提交成功才清掉。
    let f = fixture();
    play_with_writer(&f, "你怎么样了？\n/quit\n");
    play_with_writer(&f, "/retry\n/quit\n");

    let queue_path = jobs_path(&f);
    let marker = queue_path.with_file_name(format!(
        "{}.deferred",
        queue_path
            .file_name()
            .expect("the queue file has a name")
            .to_string_lossy()
    ));
    assert!(
        marker.exists(),
        "the deferred marker must survive the session end"
    );
    assert!(
        marker.exists(),
        "the deferred marker must survive the session end"
    );

    // 重启同一世界（再次打开进程就是重启）。runner 随后异步消费这份结算，
    // 所以这里不断言任务状态，只断言「提交过」：依赖列表 = 重跑后的当前回合。
    let current_turn_ids: Vec<String> = rows(&f)
        .iter()
        .filter(|(_, _, superseded, _)| superseded.is_empty())
        .map(|(id, _, _, _)| id.clone())
        .collect();
    assert!(!current_turn_ids.is_empty(), "the redone round is on disk");
    play_with_writer(&f, "/quit\n");

    assert!(
        !marker.exists(),
        "a settled display version clears the marker"
    );
    let queue = dio_bg_queue::Queue::open_without_recovery(dio_bg_queue::QueueConfig {
        db_path: queue_path,
        ..Default::default()
    })
    .expect("the queue opens");
    let jobs = queue
        .recent_of(dio_bg_queue::JobKind::StateLlm, 20)
        .expect("the jobs read");
    let settled = jobs
        .iter()
        .any(|job| {
            let depends = dio_bg_queue::dependencies_of(&job.payload);
            !depends.is_empty() && depends.iter().all(|id| current_turn_ids.contains(id))
        });
    assert!(
        settled,
        "the startup must settle the current display version: {:?}",
        jobs.iter()
            .map(|j| dio_bg_queue::dependencies_of(&j.payload))
            .collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// Finding the round.
// ---------------------------------------------------------------------------

#[test]
fn the_round_is_the_users_line_plus_the_answers_it_drove() {
    // The grouping the store already folds the transcript into is the round.
    let f = fixture();
    play(&f, "你怎么样了？\n/quit\n");

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let session = sessions.first().expect("a session");
    let groups = store.turn_groups(session, 50).expect("groups");
    assert_eq!(groups.len(), 1, "one round: {groups:?}");
    assert_eq!(groups[0].reply_count, 1, "one answer in it");
    assert!(
        groups[0].user_turn_id.is_some(),
        "the round has the user's line in it"
    );
}

#[test]
fn a_round_that_was_never_answered_is_found_by_the_marker() {
    // The `unanswered_user_turns` marker names the line nobody answered.
    // It is the only record that says "the user is looking at this line
    // because nothing came back".
    //  The model refuses, so nothing came back and the marker survived.
    let f = fixture();
    play_with(&f, "hello?\n/quit\n", dio_llm::StubChatMode::Transport);

    let store = reopen(&f);
    let sessions = store.sessions().expect("sessions read");
    let session = sessions.first().expect("a session");
    let marked = store
        .unanswered_user_turn(session)
        .expect("the marker reads")
        .expect("there is a marker");
    let record = store.turn(&marked).expect("the marked turn reads");
    assert_eq!(
        record.kind,
        SourceType::UserMessage,
        "the marker names the user's line"
    );
}

#[test]
fn a_marker_that_names_a_superseded_line_is_not_a_marker() {
    // The marker is a pointer, and a pointer can outlive what it points at.
    // A marker naming a row the conversation no longer consists of would
    // send `/edit` to rewrite a line that is already history.
    let dir = tempfile::tempdir().expect("tempdir");
    let mut repo = dio_store::SqliteCharacterMemoryRepository::open(dir.path().join("memory.db"))
        .expect("the store opens");
    let session = dio_core::session::SessionId::new("story_00000001");
    let user = dio_core::session::CharacterId::new("user_00000001");

    let turn = repo
        .append_turn(
            NewTurn::new(
                session.clone(),
                user.clone(),
                SourceType::UserMessage,
                "第一句",
            )
            .expect("a valid turn"),
        )
        .expect("appended");
    repo.remember_unanswered_user_turn(&session, &turn)
        .expect("the marker is written");
    assert!(
        dio_app::unanswered::current(&repo, &session).is_some(),
        "the marker names a current line, so it is a marker"
    );

    // The line is replaced. The marker now names a row that is history.
    let replacement = NewTurn::new(
        session.clone(),
        user,
        SourceType::UserMessage,
        "第一句（改写）",
    )
    .expect("a valid turn");
    repo.replace_turn_in_place(replacement, &turn)
        .expect("replaced");

    assert!(
        dio_app::unanswered::current(&repo, &session).is_none(),
        "a marker that names a superseded row is not a marker"
    );
}

// ---------------------------------------------------------------------------
// The "the conversation changed" signal
// ---------------------------------------------------------------------------

/// The frontend re-reads the history when the backend says so.
///
/// The owner's words: 「`/retry` 完你的前端还是显示了上一轮，OOC 就是 OOC 了，
/// 不能把问题藏起来」. The old round is withdrawn in the store (it is marked
/// superseded, and `recent_turns` filters those out) — but the screen keeps
/// whatever it already drew, and nothing was telling it to re-read.
///
/// So the backend says it, on a protocol line. The frontend recognises it and
/// re-reads; the withdrawn round is then gone because **the backend** filters
/// it, not because the frontend decided which lines to delete.
#[test]
fn a_retry_announces_that_the_conversation_changed() {
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry\n/quit\n");

    assert!(
        out.lines()
            .any(|line| line.trim() == "@note history-changed"),
        "the retry must announce the change: {out}"
    );
}

#[test]
fn an_edit_announces_that_the_conversation_changed() {
    // The same path, the other command.
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/edit 你别管了。\n/quit\n");

    assert!(
        out.lines()
            .any(|line| line.trim() == "@note history-changed"),
        "the edit must announce the change: {out}"
    );
}

/// The signal has to come **before** the human-readable line.
///
/// The Tauri protocol parser decides "the previous reply ends here" by the
/// `@` prefix — a plain line is a **continuation** of the previous reply and
/// gets appended to the character's text. So "已重发这一轮。" written as a
/// plain line lands **inside the character's line** on screen.
///
/// This is the same defect the 「…世界正在变化…」 line had before it grew the
/// `@note` prefix.
#[test]
fn the_signal_comes_before_the_line_that_explains_it() {
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry\n/quit\n");

    let lines: Vec<&str> = out.lines().collect();
    let signal = lines
        .iter()
        .position(|line| line.trim() == "@note history-changed")
        .expect("the signal is there");
    let explanation = lines
        .iter()
        .position(|line| line.trim() == "已重发这一轮。")
        .expect("the explanation is there");

    assert!(
        signal < explanation,
        "the signal must flush the previous reply first: {lines:?}"
    );
}

/// The signal has to be **at the start of its line**.
///
/// The Tauri protocol parser decides "this is a protocol line" by
/// `line.starts_with('@')`. The prompt `> ` is written by `next_line` with **no
/// trailing newline**, so a command's output lands right after it
/// (`> @note history-changed`) — and the parser would not recognise it, and
/// the line would be appended to the previous reply's text instead.
///
/// This is the same trap `@turn` fell into; the fix there was a `writeln!(out)`
/// before the marker, and this one needs the same.
#[test]
fn the_signal_stands_alone_on_its_line() {
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/retry\n/quit\n");

    let lines: Vec<&str> = out.lines().collect();
    let signal_line = lines
        .iter()
        .position(|line| line.contains("history-changed"))
        .expect("the signal is there");
    assert_eq!(
        lines[signal_line].trim(),
        "@note history-changed",
        "the signal must not share its line with the prompt: {lines:?}"
    );
}

// ---------------------------------------------------------------------------
// /continue：不新增一句用户话，让角色接着往下说。
// ---------------------------------------------------------------------------

/// 继续不是重发，也不是发言。
///
/// 三件事一起钉住，因为它们互相约束：**不新增用户行**（库里只有那一句）、
/// **不动轮号**（这一轮还是那一轮）、**多出一段角色发言**（确实接着说了）。
/// 少了第一条就变成「悄悄替你发了一句话」，少了第三条就只是个空动作。
#[test]
fn a_continue_adds_one_answer_and_no_user_line() {
    let f = fixture();
    play(&f, "你怎么样了？\n/continue\n/quit\n");

    let all = rows(&f);
    let user_lines: Vec<&str> = all
        .iter()
        .filter(|(_, kind, superseded, _)| kind == "UserMessage" && superseded.is_empty())
        .map(|(_, _, _, body)| body.as_str())
        .collect();
    assert_eq!(
        user_lines.len(),
        1,
        "继续不该替用户说第二句话：{user_lines:?}"
    );
    assert_eq!(user_lines[0], "你怎么样了？");

    let visible = visible(&f);
    assert_eq!(
        visible.len(),
        3,
        "用户那一句 + 回答 + 接着说的那一段：{visible:?}"
    );

    //  轮号 = 当前用户话数 + 1（空会话是第 1 轮的开头），所以「没说新话」
    //  这件事只能跟自己比：同样的脚本去掉 `/continue`，两边的轮号必须一样。
    let baseline = fixture();
    play(&baseline, "你怎么样了？\n/quit\n");
    assert_eq!(
        round_index(&f),
        round_index(&baseline),
        "继续没有说话，轮号不该往前走"
    );
}

/// 继续说的是**同一句话的后面**，不是新的一轮。
#[test]
fn a_continue_speaks_after_the_previous_answer() {
    let f = fixture();
    let out = play(&f, "你怎么样了？\n/continue\n/quit\n");

    //  stub 每回答一次就打印一条 `[Ling]` 台词，两次即「接着说了」。
    let spoken = out.matches("[Ling]").count();
    assert_eq!(spoken, 2, "第一次回答 + 继续之后那一段：{out}");
    assert!(
        out.contains("@turn "),
        "两段都得是第一轮那条用户话的回合：{out}"
    );
}

/// 还没有人说过话时，继续要**说明**而不是静默无事发生。
#[test]
fn a_continue_before_any_round_says_so() {
    let f = fixture();
    let out = play(&f, "/continue\n/quit\n");

    assert!(
        out.contains("没有可接着说的上一轮"),
        "空会话上的继续要说出为什么没动：{out}"
    );
    assert!(
        rows(&f).is_empty(),
        "什么都不该写进库里：{:?}",
        rows(&f)
    );
}
