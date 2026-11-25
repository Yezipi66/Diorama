//! A redo is **one** fact about the conversation, or it is nothing.
//!
//! # What the redo does
//!
//! Three writes, all about the same round:
//!
//! 1. the round's replies are withdrawn (`superseded_by` = `retracted`);
//! 2. the user's line is rewritten **where it stands**;
//! 3. the rewritten line is named as the line nobody has answered.
//!
//! # Why they have to be one transaction
//!
//! Written one at a time, a failure between them leaves a state no reader
//! could make sense of — and the worst one is the failure *after* step 1:
//! the round lost its answers and kept its old question. The old code's
//! comment said the order was chosen "to check first, then withdraw", but
//! **a check cannot prevent a failure halfway through a write**.
//!
//! So all three happen in one `IMMEDIATE` transaction on the store. These
//! tests pin both halves of that: the three land together, and a failure
//! leaves nothing behind at all.

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};

/// The marker a reply gets when it goes back with its round.
const RETRACTED: &str = dio_app::chat::RETRACTED_MARKER;

fn open(dir: &std::path::Path) -> dio_store::SqliteCharacterMemoryRepository {
    dio_store::SqliteCharacterMemoryRepository::open(dir.join("memory.db"))
        .expect("the store opens")
}

fn user() -> CharacterId {
    CharacterId::new("user_00000001")
}

fn session() -> SessionId {
    SessionId::new("story_00000001")
}

fn append(
    repo: &mut dio_store::SqliteCharacterMemoryRepository,
    kind: SourceType,
    body: &str,
) -> TurnId {
    repo.append_turn(NewTurn::new(session(), user(), kind, body).expect("a valid turn"))
        .expect("appended")
}

/// Every row of the session, oldest first, with what superseded it.
fn rows(repo: &dio_store::SqliteCharacterMemoryRepository) -> Vec<(String, String, String)> {
    repo.recent_turns(&session(), 100)
        .expect("turns read")
        .iter()
        .map(|t| {
            (
                t.id.as_str().to_string(),
                t.superseded_by.clone(),
                t.body.clone(),
            )
        })
        .collect()
}

/// The bodies a reader of the conversation would see.
fn visible(repo: &dio_store::SqliteCharacterMemoryRepository) -> Vec<String> {
    rows(repo)
        .into_iter()
        .filter(|(_, superseded, _)| superseded.is_empty())
        .map(|(_, _, body)| body)
        .collect()
}

/// A round with a user's line and one answer, as `/retry` would find it.
fn spoken_round(repo: &mut dio_store::SqliteCharacterMemoryRepository) -> (TurnId, TurnId) {
    let question = append(repo, SourceType::UserMessage, "你怎么样了？");
    let answer = append(repo, SourceType::CharacterMessage, "我没事。");
    (question, answer)
}

#[test]
fn a_redo_withdraws_the_reply_rewrites_the_line_and_marks_it_unanswered() {
    // The three steps, together.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());
    let (question, answer) = spoken_round(&mut repo);
    //  The position the question held. The redo hands it over: the old row
    //  is parked on a fresh counter value (it is history, not a position)
    //  and the replacement takes the place the question read at.
    let question_seq = repo.turn(&question).expect("the question is on disk").seq;

    let replacement = NewTurn::new(
        session(),
        user(),
        SourceType::UserMessage,
        "你怎么样，可别强撑着。",
    )
    .expect("a valid turn");
    let new_id = repo
        .redo_round_atomically(
            replacement,
            &question,
            std::slice::from_ref(&answer),
            RETRACTED,
        )
        .expect("the redo lands");

    //  1. The answer was withdrawn.
    let withdrawn = repo.turn(&answer).expect("the answer is on disk");
    assert_eq!(
        withdrawn.superseded_by, RETRACTED,
        "the answer goes back with its round"
    );

    //  2. The user's line was rewritten where it stood.
    let rewritten = repo.turn(&new_id).expect("the rewrite is on disk");
    assert_eq!(rewritten.body, "你怎么样，可别强撑着。");
    let old = repo.turn(&question).expect("the old line is on disk");
    assert_eq!(
        old.superseded_by,
        new_id.as_str(),
        "the old line points at its replacement"
    );
    //  The replacement sits at the position the old one held — the round
    //  keeps its place in the story.
    assert_eq!(
        rewritten.seq, question_seq,
        "the position was handed over: {} against {question_seq}",
        rewritten.seq
    );
    assert!(
        old.seq > question_seq,
        "the old row was parked as history, not left at a live position"
    );

    //  3. The rewritten line is the line nobody has answered.
    let marked = repo
        .unanswered_user_turn(&session())
        .expect("the marker reads")
        .expect("there is a marker");
    assert_eq!(
        marked.as_str(),
        new_id.as_str(),
        "the marker names the rewritten line"
    );

    //  And a reader sees the rewritten question with no answer beside it.
    assert_eq!(
        visible(&repo),
        vec!["你怎么样，可别强撑着。".to_owned()],
        "the round is the rewritten line alone"
    );
}

#[test]
fn a_redo_that_fails_leaves_the_round_exactly_as_it_was() {
    // The failure: the user's line has already been rewritten, so it cannot
    // be rewritten again. That is the case the old code's check was meant to
    // catch — and the case where the withdrawal had already been written.
    //
    // Nothing may be left behind: the answer must still be there, the
    // question must still say what it said, and no marker may name a line
    // that does not exist.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());
    let (question, answer) = spoken_round(&mut repo);

    //  Rewrite the line once, so it is history and cannot be rewritten
    //  again.
    let first = NewTurn::new(session(), user(), SourceType::UserMessage, "第一次改写")
        .expect("a valid turn");
    let first_id = repo
        .replace_turn_in_place(first, &question)
        .expect("the first rewrite lands");

    let before = rows(&repo);

    //  The second redo is refused.
    let second = NewTurn::new(session(), user(), SourceType::UserMessage, "第二次改写")
        .expect("a valid turn");
    let err = repo
        .redo_round_atomically(second, &question, std::slice::from_ref(&answer), RETRACTED)
        .expect_err("a line that is already history cannot be rewritten");
    assert!(
        err.to_string().contains("already superseded"),
        "the error says why: {err}"
    );

    //  Nothing changed. Not the answer (which is *not* withdrawn), not the
    //  question, not the marker.
    let after = rows(&repo);
    assert_eq!(
        before, after,
        "the failed redo changed nothing at all: {before:?} against {after:?}"
    );
    let answer_row = repo.turn(&answer).expect("the answer is on disk");
    assert!(
        answer_row.superseded_by.is_empty(),
        "the answer was not withdrawn: {after:?}"
    );
    let first_row = repo.turn(&first_id).expect("the first rewrite is on disk");
    assert_eq!(first_row.body, "第一次改写", "the question is unchanged");
}

#[test]
fn a_redo_that_fails_writes_no_marker() {
    // The marker is the third step, and it must not survive a failed redo:
    // a marker naming a line the conversation does not have would send the
    // next `/retry` to rewrite a line that is already history.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());
    let (question, _answer) = spoken_round(&mut repo);

    //  Make the line history, so the redo is refused.
    repo.replace_turn_in_place(
        NewTurn::new(session(), user(), SourceType::UserMessage, "第一次改写").expect("valid"),
        &question,
    )
    .expect("the first rewrite lands");

    let failed = NewTurn::new(session(), user(), SourceType::UserMessage, "第二次改写")
        .expect("a valid turn");
    let _ = repo.redo_round_atomically(failed, &question, &[], RETRACTED);

    let marked = repo
        .unanswered_user_turn(&session())
        .expect("the marker reads");
    assert!(
        marked.is_none(),
        "a failed redo must not leave a marker behind: {marked:?}"
    );
}

#[test]
fn a_redo_keeps_the_round_at_the_number_it_had() {
    // The store counts the rounds by the user's lines that are still
    // current, so a round that was redone is still one round. The story must
    // not gain a round because the user re-asked.
    let dir = tempfile::tempdir().expect("temp dir");
    let mut repo = open(dir.path());
    let (question, answer) = spoken_round(&mut repo);

    let before = repo
        .current_round_index(&session())
        .expect("the index reads");

    let replacement =
        NewTurn::new(session(), user(), SourceType::UserMessage, "换个说法").expect("valid");
    repo.redo_round_atomically(replacement, &question, &[answer], RETRACTED)
        .expect("the redo lands");

    let after = repo
        .current_round_index(&session())
        .expect("the index reads");
    assert_eq!(
        before, after,
        "the redo did not move the round count: {before} -> {after}"
    );
}
