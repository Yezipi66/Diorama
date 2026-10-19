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

/// The two headings `recall` prints. A test that splits on a literal that
/// also lives in production code would be asserting the copy, not the
/// behaviour; these are the substrings the split keys on, kept here so a change
/// to either heading breaks the tests that depend on the split rather than
/// silently matching the wrong half.
const MODEL_VIEW: &str = "as the model would see it";
const USER_VIEW: &str = "as the user would see it";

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

/// Rewrite a card's `name` on disk, the way a rename would.
///
/// Done by hand rather than through a command because there is no rename
/// command: the point of the test is what a *changed card* does to a body
/// stored before it, and the mechanism that changed the card is not the
/// subject.
fn rename(st: &Stage, id: &str, name: &str) -> Result<(), String> {
    let path = std::path::Path::new(&st.cards_dir).join(format!("{id}.json"));
    let raw = std::fs::read_to_string(&path).map_err(|e| format!("read card: {e}"))?;
    let mut value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("parse card: {e}"))?;
    value["core"]["name"] = serde_json::Value::String(name.to_owned());
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&value).expect("card json"),
    )
    .map_err(|e| format!("write card: {e}"))
}

#[test]
fn a_memory_outlives_the_command_that_wrote_it() {
    let st = stage();
    let body = format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi);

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
    // The model's half carries the reference, the user's half the name; either
    // one proves the body survived to disk.
    let has_reference = recalled.contains(":陆迟}}借走了她的伞");
    let has_name = recalled.contains("陆迟借走了她的伞");
    assert!(has_reference || has_name, "memory body missing: {recalled}");
}

/// One memory, two readers, one retrieval. The model's half carries the
/// braced reference — `{{char_00000002:陆迟}}` — because retrieval, dedup and
/// relationship updates resolve by id and this is the only place ids reach the
/// prompt. The user's half carries the bare name and not one byte of `char_`.
///
/// The id comes **first** in the reference rather than the name for a reason
/// that is worth stating: a Markdown link (`[陆迟](char_00000002)`) puts the
/// snapshot where a model reads first and the identity in a destination
/// attribute, so a renamed character goes on being called by the old name. With
/// the id first, the name beside it is a display layer the cast overwrites.
#[test]
fn one_recall_gives_the_model_the_id_and_the_user_only_the_name() {
    let st = stage();
    remember(&st, &format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi)).expect("remember");

    let recalled = recall(&st, "伞").expect("recall");
    let model_view = recalled
        .split(MODEL_VIEW)
        .nth(1)
        .and_then(|rest| rest.split(USER_VIEW).next())
        .expect("a rendered section for the model");
    assert!(
        model_view.contains(&st.lu_chi),
        "the model lost the id it resolves against: {model_view}"
    );
    assert!(
        model_view.contains("陆迟"),
        "the model's own view should still read as a person: {model_view}"
    );

    let user_view = recalled
        .split(USER_VIEW)
        .nth(1)
        .expect("a rendered section for the user");
    assert!(
        user_view.contains("陆迟借走了她的伞"),
        "the user should read a name: {user_view}"
    );
    assert!(
        !user_view.contains("char_"),
        "an id reached the user's half of the output: {user_view}"
    );
    assert!(
        !user_view.contains('{'),
        "braces reached the user's half of the output: {user_view}"
    );
}

/// A body in the **old** spelling never reaches the model.
///
/// The old `{{char:ID}}` form carried no name, so it could only be read by
/// looking the id up in a cast that might no longer hold the character. The
/// one spelling is `{{id:名字}}`, and a body in the other one is a body the
/// reader cannot read at all.
///
/// The refusal happens at the **door** now, not at the read: the write gate
/// refuses a body the reader could not read, so the body never reaches the
/// store. (The read side still drops what it cannot render — bodies that
/// reached the store before the gate existed — and that safety net is
/// exercised in `dio_retrieval`'s own suite.)
///
/// The refusal must not be silent: the id never reaches the model's half
/// and never reaches the user's half as if it were a name.
#[test]
fn a_legacy_spelling_placeholder_is_refused_rather_than_resolved() {
    let st = stage();
    // A readable body first, so the recall has a model half to speak of.
    remember(&st, &format!("{{{{{}:陆迟}}}}把伞挂在了门后", st.lu_chi)).expect("remember");

    let err = remember(&st, &format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi))
        .expect_err("the old spelling is not read any more");
    assert!(matches!(err, AppError::Usage(_)), "{err:?}");

    let recalled = recall(&st, "伞").expect("recall");
    let model_view = recalled
        .split(MODEL_VIEW)
        .nth(1)
        .and_then(|rest| rest.split(USER_VIEW).next())
        .expect("a rendered section for the model");
    assert!(
        !model_view.contains("{{char:"),
        "the legacy spelling must not reach the model: {model_view}"
    );
    assert!(
        !model_view.contains("借走了她的伞"),
        "the refused body must not reach the model: {model_view}"
    );

    let user_view = recalled
        .split(USER_VIEW)
        .nth(1)
        .expect("a rendered section for the user");
    assert!(
        !user_view.contains("char_"),
        "an id reached the user's half of the output: {user_view}"
    );
}

/// The property that makes the name worth storing: it is a snapshot, and the
/// card overwrites it. A body written while the character was called 陆迟 reads
/// with the current name after a rename, with no migration and no rewrite.
#[test]
fn a_rename_reaches_a_memory_written_under_the_old_name() {
    let st = stage();
    remember(&st, &format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi)).expect("remember");

    rename(&st, &st.lu_chi, "迟暮").expect("rename");

    let recalled = recall(&st, "伞").expect("recall");
    let model_view = recalled
        .split(MODEL_VIEW)
        .nth(1)
        .and_then(|rest| rest.split(USER_VIEW).next())
        .expect("a rendered section for the model");
    assert!(
        model_view.contains("{{char_") && model_view.contains(":迟暮}"),
        "the stale name is still being shown: {model_view}"
    );
}

/// Two characters, one name. The name is the display layer, so it cannot be what
/// a reference resolves on — the ids stay apart in both readers' halves.
#[test]
fn two_characters_who_share_a_name_stay_two_memories() {
    let st = stage();
    let twin = cards::create_card(&st.cards_dir, "陆迟", "人类", "同名的人")
        .expect("a third card")
        .card
        .character_id
        .to_string();
    assert_ne!(twin, st.lu_chi, "the fixture needs two distinct ids");

    remember(&st, &format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi)).expect("first");
    remember(&st, &format!("{{{{{}:陆迟}}}}把另一把伞留在了门口", twin)).expect("second");

    let recalled = recall(&st, "伞").expect("recall");
    assert!(
        recalled.contains(&st.lu_chi) && recalled.contains(&twin),
        "both ids must survive into the model's view: {recalled}"
    );
}

/// The two halves of one recall, on a body that names its actor by id — the
/// form a self-written memory actually has.
///
/// This is the case the split exists for. A `{{id:名字}}` placeholder is
/// resolved by the renderer for everybody, so it cannot distinguish the two
/// readers. A bare id inside a sentence is the model's half of the contract:
/// it must survive into the retrieval text, because that is what the model
/// resolves relationships and dedup against, and the same sentence rendered
/// for a person must read as a name.
///
/// Both halves come out of one retrieval in one command, so a change that
/// quietly starts resolving ids for the model — the tempting shortcut, since it
/// would make the output look uniformly friendly — fails here.
#[test]
fn a_self_written_id_reaches_the_model_and_never_reaches_the_user() {
    let st = stage();
    // The self-write body form: the actor named by id, in prose.
    let body = format!("{}替我挡下了一箭", st.lu_chi);
    remember(&st, &body).expect("remember the self-write form");

    let recalled = recall(&st, "箭").expect("recall");

    let model_view = recalled
        .split(MODEL_VIEW)
        .nth(1)
        .and_then(|rest| rest.split(USER_VIEW).next())
        .expect("a rendered section for the model");
    assert!(
        model_view.contains(&st.lu_chi),
        "the model lost the id it is supposed to resolve against: {model_view}"
    );

    let user_view = recalled
        .split(USER_VIEW)
        .nth(1)
        .expect("a rendered section for the user");
    assert!(
        user_view.contains("陆迟替我挡下了一箭"),
        "the user should read a name: {user_view}"
    );
    assert!(
        !user_view.contains("char_"),
        "an id reached the user's half of the output: {user_view}"
    );
}

#[test]
fn repeating_the_identical_command_replays_instead_of_filing_a_second_copy() {
    let st = stage();
    let body = format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi);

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
    remember(&st, &format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi)).expect("first");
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
    remember(&st, &format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi)).expect("write");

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

// ---------------------------------------------------------------------------
// The write gate scans the body
// ---------------------------------------------------------------------------

/// A body in the **old** spelling is refused at the door, and nothing
/// lands in the store.
///
/// This is the silent-data-loss case: the reader refuses a body it cannot
/// read, and the refusal drops the whole memory from the model's half
/// rather than handing it over with its braces. A body that landed
/// unreadable would therefore be a body that is stored and never seen —
/// the command would report "stored", the count would go up, and the
/// model would never learn the fact happened.
#[test]
fn a_legacy_spelling_body_is_refused_and_nothing_is_stored() {
    let st = stage();
    let body = format!("{{{{char:{}}}}}借走了她的伞", st.lu_chi);

    let err = remember(&st, &body).expect_err("the old spelling is not read any more");
    assert!(matches!(err, AppError::Usage(_)), "{err:?}");

    // The message says what to write instead, because a refusal nobody can
    // act on is a dead end.
    let text = err.to_string();
    assert!(text.contains("名字"), "{text}");
    assert!(text.contains("char:"), "{text}");

    // And the store is untouched: the count is the assertion, not the
    // error message.
    let recalled = recall(&st, "伞").expect("recall");
    assert!(
        recalled.contains("lexical:    0 candidates"),
        "a refused body must not be in the store: {recalled}"
    );
}

/// A body in the **new** spelling is stored, as before.
#[test]
fn a_current_spelling_body_is_stored() {
    let st = stage();
    let body = format!("{{{{{}:陆迟}}}}借走了她的伞", st.lu_chi);

    let written = remember(&st, &body).expect("the current spelling is accepted");
    assert!(written.contains("outcome:    stored"), "{written}");
    assert!(written.contains("in scope:   1 memory"), "{written}");
}

/// A body with **no** placeholder is stored, as before.
///
/// The self-write form names its actor by bare id — `char_00000102 替我挡下
/// 一箭` — and that is prose, not a reference. There is nothing for the
/// reader to misread, so the gate has nothing to refuse.
#[test]
fn a_body_with_no_placeholder_is_stored() {
    let st = stage();
    let body = format!("{}替我挡下了一箭", st.lu_chi);

    let written = remember(&st, &body).expect("a plain body is accepted");
    assert!(written.contains("outcome:    stored"), "{written}");
    assert!(written.contains("in scope:   1 memory"), "{written}");
}

/// A body whose placeholder is **malformed** is refused too — a bad id, an
/// unclosed brace, a reference with nothing beside it.
///
/// These are the shapes `scan` refuses, and a body carrying one of them is
/// exactly as unreadable as one in the old spelling: the reader drops the
/// whole memory, so the write must not let it in.
#[test]
fn a_malformed_placeholder_body_is_refused_and_nothing_is_stored() {
    let st = stage();
    for body in [
        // A short id: seven digits where nine belong.
        "{{char_0000002:陆迟}}借走了她的伞".to_owned(),
        // An unclosed reference.
        "{{char_00000002:陆迟借走了她的伞".to_owned(),
        // A reference with no name beside it.
        "{{char_00000002:}}借走了她的伞".to_owned(),
    ] {
        let err = remember(&st, &body).expect_err("a malformed body is refused");
        assert!(matches!(err, AppError::Usage(_)), "{body}: {err:?}");

        let recalled = recall(&st, "伞").expect("recall");
        assert!(
            recalled.contains("lexical:    0 candidates"),
            "a refused body must not be in the store: {body} -> {recalled}"
        );
    }
}

/// A body that was stored **before** the gate existed is still refused on
/// the way in — the gate does not make an old body legal, and it does not
/// have to: what matters is that a new one cannot slip past.
#[test]
fn the_gate_refuses_the_old_spelling_even_though_the_body_is_otherwise_ordinary() {
    let st = stage();
    // A body that reads like a sentence and names nobody the reader can
    // resolve.
    let body = "{{char:char_00000002}}在东京住了三年。";
    let err = remember(&st, body).expect_err("the old spelling is not read any more");
    assert!(matches!(err, AppError::Usage(_)), "{err:?}");
}
