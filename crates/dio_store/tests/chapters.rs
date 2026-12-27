//! 章节：章 / 节 / 小节的规则、引用跟随版本、原文已改动、出场角色、记忆来源。

use dio_core::memory::SourceType;
use dio_core::session::{CharacterId, SessionId};
use dio_core::transcript::{NewTurn, TranscriptStore, TurnId};
use dio_store::{ChapterLevel, ChapterMemoryMode, SqliteCharacterMemoryRepository};
use tempfile::tempdir;

const SESSION: &str = "story_00000001";
const USER: &str = "user_00000001";
const CHAR_A: &str = "char_00000001";
const CHAR_B: &str = "char_00000002";

fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
    let dir = tempdir().expect("temp dir");
    let path = dir.path().join("memory.db");
    (
        SqliteCharacterMemoryRepository::open(&path).expect("store"),
        dir,
    )
}

fn session() -> SessionId {
    SessionId::new(SESSION)
}

fn say(repo: &mut SqliteCharacterMemoryRepository, who: &str, body: &str) -> TurnId {
    let kind = if who.starts_with("user_") {
        SourceType::UserMessage
    } else {
        SourceType::CharacterMessage
    };
    repo.append_turn(NewTurn::new(session(), CharacterId::new(who), kind, body).expect("a turn"))
        .expect("append")
}

/// 六句话：u a u b u a
fn six(r: &mut SqliteCharacterMemoryRepository) -> Vec<TurnId> {
    vec![
        say(r, USER, "一"),
        say(r, CHAR_A, "二"),
        say(r, USER, "三"),
        say(r, CHAR_B, "四"),
        say(r, USER, "五"),
        say(r, CHAR_A, "六"),
    ]
}

#[test]
fn a_chapter_may_take_lines_that_are_not_contiguous() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let id = r
        .create_chapter(
            &session(),
            ChapterLevel::Chapter,
            "",
            "第一章",
            &[t[4].clone(), t[0].clone(), t[2].clone()],
        )
        .expect("chapter");
    let list = r.list_chapters(&session()).expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, id);
    assert_eq!(
        list[0].turns,
        vec![t[0].clone(), t[2].clone(), t[4].clone()],
        "按故事顺序"
    );
    assert!(!list[0].summary_stale && !list[0].memory_stale);
}

#[test]
fn levels_may_not_be_skipped_and_children_stay_inside_their_parent() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..4])
        .expect("chapter");
    // 小节直接挂在章下：拒绝。
    assert!(r
        .create_chapter(&session(), ChapterLevel::Subsection, &ch, "小节", &t[0..1])
        .is_err());
    // 节没有上级：拒绝。
    assert!(r
        .create_chapter(&session(), ChapterLevel::Section, "", "节", &t[0..1])
        .is_err());
    // 节取了章外的话：拒绝。
    assert!(r
        .create_chapter(&session(), ChapterLevel::Section, &ch, "节", &t[3..5])
        .is_err());
    let sec = r
        .create_chapter(&session(), ChapterLevel::Section, &ch, "节", &t[0..2])
        .expect("section");
    r.create_chapter(&session(), ChapterLevel::Subsection, &sec, "小节", &t[1..2])
        .expect("subsection");
    let list = r.list_chapters(&session()).expect("list");
    let levels: Vec<_> = list.iter().map(|c| c.level).collect();
    assert_eq!(
        levels,
        [
            ChapterLevel::Chapter,
            ChapterLevel::Section,
            ChapterLevel::Subsection
        ]
    );
}

#[test]
fn the_same_level_does_not_overlap() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    r.create_chapter(&session(), ChapterLevel::Chapter, "", "一", &t[0..3])
        .expect("one");
    assert!(r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "二", &t[2..5])
        .is_err());
    r.create_chapter(&session(), ChapterLevel::Chapter, "", "二", &t[3..6])
        .expect("two");
    let list = r.list_chapters(&session()).expect("list");
    assert_eq!(
        list.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(),
        ["一", "二"]
    );
}

#[test]
fn an_edited_line_stays_in_its_chapter_and_marks_it_changed() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..2])
        .expect("ch");
    r.save_chapter_summary(&ch, "开头。").expect("summary");
    r.mark_chapter_memory_written(&ch).expect("written");
    let before = r.list_chapters(&session()).expect("list");
    assert!(!before[0].summary_stale && !before[0].memory_stale);

    let v2 = r.edit_turn_text_in_place("二（改）", &t[1]).expect("edit");
    let after = r.list_chapters(&session()).expect("list");
    assert_eq!(
        after[0].turns,
        vec![t[0].clone(), v2.clone()],
        "引用跟着新版本走"
    );
    assert!(after[0].summary_stale && after[0].memory_stale);
    let lines = r.chapter_lines(&ch).expect("lines");
    assert_eq!(lines[1].body, "二（改）");

    // 切回旧版本：原文又和摘要保存时一样了。
    r.activate_turn_version(&t[1]).expect("switch back");
    let back = r.list_chapters(&session()).expect("list");
    assert!(!back[0].summary_stale);

    // 重新保存摘要，标记消失。
    r.activate_turn_version(&v2).expect("switch");
    r.save_chapter_summary(&ch, "开头（新）。").expect("resave");
    assert!(!r.list_chapters(&session()).expect("list")[0].summary_stale);
}

#[test]
fn narrowing_a_chapter_drops_lines_its_children_no_longer_may_hold() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..4])
        .expect("ch");
    let sec = r
        .create_chapter(&session(), ChapterLevel::Section, &ch, "节", &t[2..4])
        .expect("sec");
    r.set_chapter_turns(&ch, &t[0..3]).expect("narrow");
    let list = r.list_chapters(&session()).expect("list");
    let section = list.iter().find(|c| c.id == sec).expect("section kept");
    assert_eq!(section.turns, vec![t[2].clone()]);
}

#[test]
fn deleting_a_chapter_takes_its_children_and_keeps_memories_unlinked() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..4])
        .expect("ch");
    let sec = r
        .create_chapter(&session(), ChapterLevel::Section, &ch, "节", &t[0..2])
        .expect("sec");
    r.link_chapter_memory(
        &sec,
        "M-1",
        &CharacterId::new(CHAR_A),
        ChapterMemoryMode::Unified,
        false,
    )
    .expect("link");
    assert!(r
        .list_chapters(&session())
        .expect("list")
        .iter()
        .any(|c| c.has_memories));
    r.delete_chapter(&ch).expect("delete");
    assert!(r.list_chapters(&session()).expect("list").is_empty());
    assert!(r
        .chapter_memory_links(&session(), None, None, None)
        .expect("links")
        .is_empty());
}

#[test]
fn the_cast_is_everyone_who_spoke_or_was_present() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..2])
        .expect("ch");
    let cast = r.chapter_cast(&ch).expect("cast");
    assert!(cast.contains(&CharacterId::new(USER)));
    assert!(cast.contains(&CharacterId::new(CHAR_A)));
}

#[test]
fn a_character_sees_the_lines_spoken_where_they_were() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    r.create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..4])
        .expect("ch");
    let lines = r
        .character_lines(&session(), &CharacterId::new(CHAR_B), &[])
        .expect("lines");
    assert!(lines.iter().any(|l| l.speaker.as_str() == CHAR_B));
    // 第五、六句没分进章，不出现。
    assert!(lines.iter().all(|l| l.seq
        <= r.chapter_lines(&r.list_chapters(&session()).unwrap()[0].id)
            .unwrap()[3]
            .seq));
}

#[test]
fn memory_links_filter_by_chapter_character_and_mode() {
    let (mut r, _d) = repo();
    let t = six(&mut r);
    let ch = r
        .create_chapter(&session(), ChapterLevel::Chapter, "", "章", &t[0..4])
        .expect("ch");
    let a = CharacterId::new(CHAR_A);
    let b = CharacterId::new(CHAR_B);
    r.link_chapter_memory(&ch, "M-1", &a, ChapterMemoryMode::Unified, false)
        .expect("1");
    r.link_chapter_memory(&ch, "M-2", &a, ChapterMemoryMode::Each, false)
        .expect("2");
    r.link_chapter_memory(&ch, "M-3", &b, ChapterMemoryMode::Unified, true)
        .expect("3");
    let unified = r
        .chapter_memory_links(
            &session(),
            Some(&ch),
            None,
            Some(ChapterMemoryMode::Unified),
        )
        .expect("unified");
    assert_eq!(
        unified
            .iter()
            .map(|l| l.memory.as_str())
            .collect::<Vec<_>>(),
        ["M-1", "M-3"]
    );
    let of_a = r
        .chapter_memory_links(&session(), None, Some(&a), None)
        .expect("a");
    assert_eq!(of_a.len(), 2);
    // 同一条记忆再记一次是覆盖，不是第二条来源。
    r.link_chapter_memory(&ch, "M-1", &a, ChapterMemoryMode::Unified, true)
        .expect("again");
    let again = r
        .chapter_memory_links(
            &session(),
            Some(&ch),
            Some(&a),
            Some(ChapterMemoryMode::Unified),
        )
        .expect("again");
    assert_eq!(again.len(), 1);
    assert!(again[0].include_private);
}

#[test]
fn the_world_background_round_trips() {
    let (mut r, _d) = repo();
    assert_eq!(r.world_background(&session()).expect("empty"), "");
    r.set_world_background(&session(), "data:image/jpeg;base64,AAAA")
        .expect("set");
    assert_eq!(
        r.world_background(&session()).expect("read"),
        "data:image/jpeg;base64,AAAA"
    );
    r.set_world_background(&session(), "").expect("clear");
    assert_eq!(r.world_background(&session()).expect("cleared"), "");
}
