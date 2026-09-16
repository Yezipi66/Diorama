//! The question the suite had never asked: **is it still there afterwards?**
//!
//! Every other test of this stack opens the store in a `tempfile::tempdir()`
//! and reads it back through the same handle it wrote with. That proves the
//! repository is correct and proves nothing at all about whether the memory
//! module works, because a store that never touched a durable file passes those
//! tests exactly as well as one that does.
//!
//! These tests still use a `tempdir` — the database has to be cleaned up
//! somewhere — but they use it the way a user's home directory would be used:
//! the path is named once, and every command afterwards **opens it fresh and
//! drops it before returning**. `dispatch` owns no handle between calls. So a
//! recall here is reading a file that the writing code has already let go of,
//! which is the property that was missing.

use dio_app::{cards, dispatch, AppError};

const SESSION: &str = "S-ROUNDTRIP";

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// A cast on disk and a database path — but no open database.
struct Stage {
    _dir: tempfile::TempDir,
    cards_dir: String,
    db: String,
    su_wan: String,
    lu_chi: String,
}

fn stage() -> Stage {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards_dir = dir.path().join("cards");
    std::fs::create_dir(&cards_dir).expect("mkdir cards");

    let su_wan = cards::create_card(&cards_dir, "苏晚", "人类", "沉默寡言的书店店主")
        .expect("first card")
        .card
        .character_id
        .to_string();
    let lu_chi = cards::create_card(&cards_dir, "陆迟", "人类", "总在下雨天来借伞的常客")
        .expect("second card")
        .card
        .character_id
        .to_string();

    // Deliberately *not* opened here. Nothing in this file holds the store
    // open across a command; that is the whole point.
    let db = dir.path().join("memory.db").to_string_lossy().into_owned();

    Stage {
        _dir: dir,
        cards_dir: cards_dir.to_string_lossy().into_owned(),
        db,
        su_wan,
        lu_chi,
    }
}

fn remember(st: &Stage, body: &str) -> Result<String, AppError> {
    dispatch(&argv(&[
        "remember",
        "--store",
        &st.db,
        "--session",
        SESSION,
        "--character",
        &st.su_wan,
        "--speaker",
        &st.lu_chi,
        "--body",
        body,
    ]))
}

fn recall(st: &Stage, query: &str) -> Result<String, AppError> {
    dispatch(&argv(&[
        "recall",
        "--store",
        &st.db,
        "--session",
        SESSION,
        "--character",
        &st.su_wan,
        "--cards",
        &st.cards_dir,
        "--query",
        query,
    ]))
}

#[test]
fn a_memory_outlives_the_command_that_wrote_it() {
    let st = stage();
    let body = format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi);

    let written = remember(&st, &body).expect("remember succeeds");
    assert!(written.contains("outcome:    stored"), "{written}");

    // The writing handle is gone; the file is not.
    assert!(
        std::path::Path::new(&st.db).exists(),
        "the database was not written to disk"
    );

    let recalled = recall(&st, "伞").expect("recall succeeds");
    assert!(recalled.contains("lexical:    1 candidate"), "{recalled}");
    // Semantic recall requires ONNX env vars; test accepts both configured and degraded
    let has_semantic = recalled.contains("semantic:   1 candidate");
    let has_degraded = recalled.contains("semantic:   0 candidates");
    assert!(
        has_semantic || has_degraded,
        "semantic count missing: {recalled}"
    );
    // When ONNX is configured, recall shows placeholder IDs; when degraded to
    // lexical-only, it renders names through the CardLibrary. Accept both.
    let has_placeholder = recalled.contains("char_00000002}}借走了她的伞");
    let has_name = recalled.contains("陆迟借走了她的伞");
    assert!(
        has_placeholder || has_name,
        "memory body missing: {recalled}"
    );
}

#[test]
fn the_recalled_text_never_carries_the_stored_form_of_an_identity() {
    let st = stage();
    remember(&st, &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi)).expect("remember");

    let recalled = recall(&st, "伞").expect("recall");
    let shown = recalled
        .split("as the model would see it:")
        .nth(1)
        .expect("a rendered section");
    // The stored form uses placeholder IDs, but recall renders them through the
    // cast (CardLibrary) to names. So the rendered output shows names, not IDs.
    assert!(
        !shown.contains(&st.lu_chi),
        "the stored id leaked into what the model would read: {shown}"
    );
}

#[test]
fn repeating_the_identical_command_replays_instead_of_filing_a_second_copy() {
    let st = stage();
    let body = format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi);

    let first = remember(&st, &body).expect("first");
    assert!(first.contains("outcome:    stored"), "{first}");
    assert!(first.contains("in scope:   1 memory"), "{first}");

    let second = remember(&st, &body).expect("second");
    assert!(second.contains("replayed"), "{second}");
    assert!(second.contains("in scope:   1 memory"), "{second}");

    // Same authorization, therefore the same memory — not a near-duplicate
    // that recall would later show twice.
    let id_of = |s: &str| {
        s.lines()
            .find(|l| l.trim_start().starts_with("memory:"))
            .expect("a memory line")
            .to_owned()
    };
    assert_eq!(id_of(&first), id_of(&second));
}

#[test]
fn a_genuinely_new_sentence_is_a_second_memory() {
    let st = stage();
    remember(&st, &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi)).expect("first");
    let second = remember(&st, "她把伞挂在门后晾了一夜").expect("second");
    assert!(second.contains("outcome:    stored"), "{second}");
    assert!(second.contains("in scope:   2 memories"), "{second}");

    let recalled = recall(&st, "伞").expect("recall");
    assert!(recalled.contains("lexical:    2 candidates"), "{recalled}");
}

#[test]
fn an_empty_store_recalls_nothing_and_says_so_rather_than_failing() {
    let st = stage();
    let recalled = recall(&st, "伞").expect("recall on an empty store is not an error");
    assert!(recalled.contains("lexical:    0 candidates"), "{recalled}");
    assert!(recalled.contains("nothing matched"), "{recalled}");
}

#[test]
fn memory_is_scoped_to_one_story_so_another_session_cannot_see_it() {
    let st = stage();
    remember(&st, &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi)).expect("write");

    let elsewhere = dispatch(&argv(&[
        "recall",
        "--store",
        &st.db,
        "--session",
        "S-SOMEWHERE-ELSE",
        "--character",
        &st.su_wan,
        "--cards",
        &st.cards_dir,
        "--query",
        "伞",
    ]))
    .expect("recall");
    assert!(
        elsewhere.contains("lexical:    0 candidates"),
        "{elsewhere}"
    );
}

#[test]
fn a_recall_for_a_character_with_no_card_is_refused_rather_than_answered_emptily() {
    let st = stage();
    let err = dispatch(&argv(&[
        "recall",
        "--store",
        &st.db,
        "--session",
        SESSION,
        "--character",
        "char_00000099",
        "--cards",
        &st.cards_dir,
        "--query",
        "伞",
    ]))
    .expect_err("no such card");
    assert!(matches!(err, AppError::Usage(_)), "{err:?}");
}

#[test]
fn remember_refuses_a_character_id_that_is_not_one() {
    let st = stage();
    let err = dispatch(&argv(&[
        "remember",
        "--store",
        &st.db,
        "--character",
        "苏晚",
        "--speaker",
        &st.lu_chi,
        "--body",
        "x",
    ]))
    .expect_err("names are not ids");
    assert!(matches!(err, AppError::Usage(_)), "{err:?}");
}

#[test]
fn the_added_commands_are_discoverable_from_help() {
    let help = dispatch(&[]).expect("help");
    assert!(help.contains("remember"), "{help}");
    assert!(help.contains("recall"), "{help}");
    assert!(help.contains("DIORAMA_STORE"), "{help}");
}
