//! The visibility matrix is actually written when a character is handed a
//! history with someone else's line missing from it.
//!
//! # What this file is here to catch
//!
//! `dio_store`'s v24 tests prove the *storage* answers correctly, and
//! `dio_app`'s perspective filter proved the *filtering* was correct long
//! before either existed. Neither of them can see the join: the filter is a
//! pure function that leaves no trace, so a version of it that records
//! nothing is a version every other test still passes.
//!
//! That is precisely the shape this contract closes. So the assertions here
//! are made against the store after a **real conversation** through
//! `run_chat_multi_char` — two characters in different rooms, two user lines
//! so the cross-scene observer is guaranteed to speak, `visibility_map` asked
//! about every turn that was actually recorded.
//!
//! # Why the scene split is 大厅 / 后院
//!
//! 判据是 [`is_audible`]：三级全等才听得见。所以 `full` 和 `dropped` 两支都得
//! 在场，测试才说得出事情。同一个场景只会写出一列 `full`，那种数据换成一个
//! 常量写行也照样过。
//!
//! [`is_audible`]: dio_core::session::position::is_audible

use std::path::PathBuf;

use dio_app::chat::{run_chat_multi_char, ChatArgs, PipedLines};

/// Answers with an action line.
///
/// 这条理由已经随着 `filtered` 一起作废了：以前跨场景的人拿到的是**剪过动作的
/// 同一句**，所以 `full` 和 `filtered` 得靠文本本身才分得开。现在跨场景就是没有
/// 这一句，写什么都一样。留着它是因为真人设就是这么说话，落库的那几行应该长得
/// 像界面以后要读的东西。
struct ActionChat;

impl dio_llm::ChatModel for ActionChat {
    fn reply(
        &self,
        _request: &dio_llm::ChatRequest<'_>,
    ) -> Result<dio_llm::ChatReply, dio_llm::ChatModelError> {
        Ok(dio_llm::ChatReply::new(
            "她 *抬手* 把灯芯挑亮了一点（火光抖了一下）".to_owned(),
        ))
    }

    fn metadata(&self) -> &dio_llm::ChatModelMetadata {
        use std::sync::OnceLock;
        static META: OnceLock<dio_llm::ChatModelMetadata> = OnceLock::new();
        META.get_or_init(|| dio_llm::ChatModelMetadata {
            provider: "action".into(),
            model: "e2e".into(),
        })
    }
}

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

    let a = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Painter",
        "human",
        "a painter who keeps to the main hall",
    )
    .expect("cast card A")
    .card
    .character_id
    .to_string();
    let b = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::Cast,
        "Healer",
        "human",
        "a healer who withdraws to the back courtyard",
    )
    .expect("cast card B")
    .card
    .character_id
    .to_string();
    let me = dio_app::cards::create_card_in(
        &cards,
        dio_app::cards::IdNamespace::User,
        "Traveller",
        "human",
        "the person at the keyboard",
    )
    .expect("persona card")
    .card
    .character_id
    .to_string();

    Fixture {
        _dir: dir,
        cards,
        db,
        a,
        b,
        me,
    }
}

/// A in the main hall, B in the back courtyard: same realm, different scene.
/// One shared room would produce only `full` verdicts and prove nothing.
fn args(f: &Fixture) -> ChatArgs {
    ChatArgs::parse(&[
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
        "--characters".to_owned(),
        format!("{a}@长安:酒馆:大厅,{b}@长安:酒馆:后院", a = f.a, b = f.b),
    ])
    .expect("args parse")
}

/// The roster `run_chat_multi_char` binds.
///
/// Passed explicitly, as `pre_speech_self_check` does: the multi-char loop
/// takes the live roster as an argument and `--characters` only decides which
/// entry point runs. Omitting it runs a session with nobody in it, which
/// round-robin indexes into and panics on.
fn roster(f: &Fixture) -> Vec<CastMember> {
    let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("library loads");
    [
        (f.a.as_str(), "长安", "大厅"),
        (f.b.as_str(), "长安", "后院"),
    ]
    .iter()
    .map(|(id, realm, scene)| {
        let id = dio_core::session::CharacterId::new(*id);
        let card = library.get(&id).expect("card on disk").card.clone();
        (
            id,
            card,
            dio_core::session::position::CharacterPosition::new(*realm, "酒馆", *scene),
            dio_core::session::position::HealthStatus::Normal,
        )
    })
    .collect()
}

type CastMember = (
    dio_core::session::CharacterId,
    dio_core::character_card::CharacterCard,
    dio_core::session::position::CharacterPosition,
    dio_core::session::position::HealthStatus,
);

/// Every `(turn_id, observer, verdict)` row, read back from the store.
fn matrix(f: &Fixture) -> Vec<(String, String, String)> {
    use dio_core::transcript::TranscriptStore;

    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    if sessions.is_empty() {
        return Vec::new();
    }
    let turns = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| t.id.as_str().to_string())
        .collect::<Vec<_>>();
    store
        .visibility_map(&sessions[0], &turns)
        .expect("visibility read")
}

/// The piped script of lines the user types into the session below.
///
/// # Why two lines and not one
///
/// A verdict is only reached when the render window contains *another
/// character's* line — the observer's own line is judged `own` by construction,
/// and a window holding nothing but the user's line has no character turn to
/// filter at all. So the recording the join is about can only happen from the
/// **second** character to speak.
///
/// The first user line, however, gets exactly one guaranteed response and then
/// hands the loop over to the director's decay: whether a second character
/// answers the same user line is a probabilistic draw
/// (`MultiCharDirector::should_continue`, geometric q=0.7), which is a ~30%
/// chance of recording nothing. A test that rides that flip is a flaky test.
///
/// Prompting a second time settles it: each user line opens with
/// `consecutive_responses == 0`, where decay always allows one response. Two
/// lines therefore guarantee at least one cross-observer judgement
/// (A 大厅 ↔ B 后院) without the loop ever needing to draw twice in a row.
fn script() -> &'static str {
    "（她抬手把灯芯挑亮了一点。）\n（后院的灯也亮了。）\n/quit\n"
}

fn play(f: &Fixture) {
    let members = roster(f);
    let mut out: Vec<u8> = Vec::new();
    //  `decay_factor = 1.0`：不衰减，每个在场角色都会接一次。
    //
    //  这条用例要的是「被挡掉的那句话留下了判定」，而那位观察者在另一个
    //  场景、只有轮到它说话时才会判到别人的句子。默认的 0.7 是掷硬币：
    //  同一份脚本三次里红两次，而每次红都在讲同一个故事 —— 它想测的东西
    //  根本没发生（本文件开头的注释也承认这一点，只是低估了频率）。
    //  把抽签关掉，测的就只剩判定本身。
    let mut settings = dio_app::Settings::default();
    settings.decay_factor = 1.0;
    let _turns = run_chat_multi_char(
        &args(f),
        &settings,
        &mut PipedLines::new(script().as_bytes()),
        &mut out,
        &ActionChat,
        "http://localhost",
        Some(dio_llm::StubWriteModel::new()),
        None,
        None,
        members,
    );
}

#[test]
fn only_the_characters_that_can_hear_the_player_answer() {
    // 一条用例钉两件事：
    //
    // 一、**判定留下了记录** —— 这张表不是空的，前端「视角」才有东西可标。
    // 二、**不在场的人不会被叫起来回答** —— B 在后院，玩家在（种子位置给的）
    //     大厅，所以 B 从头到尾没被选中，它的判定一行也没有。
    //
    // 第二件以前是坏的：候选池只看「能不能说话」，不看「听不听得见」，于是
    // 后院的人会去回答大厅里的那句话。它的提示里又没有那句（历史按场景过滤
    // 掉了），它只能接着自己上一句往下说。以前这条用例里那些跨场景的
    // `dropped` 行就是这么来的 —— 那不是判定正确，那是问了不该问的人。
    //
    // `dropped` 能不能被写下来，由 `dio_store` 的 `v24_turn_visibility` 覆盖
    // （四种判定都验了存与读）。
    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    assert!(
        !matrix.is_empty(),
        "the filter ran, but nothing recorded the verdict — \
         `visibility_map` is empty, so the UI has nothing to highlight with"
    );

    // Exactly the four verdicts the schema names, and nothing invented.
    for (turn, observer, verdict) in &matrix {
        assert!(
            matches!(
                verdict.as_str(),
                "full" | "dropped" | "unknown" | "own"
            ),
            "turn {turn} judged {observer} as {verdict:?}, which the schema \
             does not name"
        );
    }

    // 跨场景那一支现在叫 `dropped`：观察者手里没有那句话，不是有一句剪过的。
    // 这个名字是步骤 3 的核心 —— 以前它写 `filtered`，而 schema 里 `filtered`
    // 的定义是「剥掉动作、对白仍给出」，模型其实一个字都没收到，审计和实收
    // 反着写。
    //
    // 只认 `dropped`，不认「`dropped` 或 `full`」：名册被拆在两个场景里，每一
    // 条跨观察者的行都该走到这一支。一列只会说 `full` 的记录，就是本文件开头
    // 说的那个「换成常量也照样过」的东西。
    //  A 在大厅，听得见玩家，它该在表里。
    assert!(
        matrix.iter().any(|(_, observer, _)| observer == &f.a),
        "大厅里的人没有被判过 —— 表是空的，视角没东西可标：{matrix:?}"
    );
    //  B 在后院。它听不见大厅这句话，所以它根本不该被叫起来回答；
    //  一旦它出现在表里，说明候选池又只看健康、不看在场了。
    assert!(
        !matrix.iter().any(|(_, observer, _)| observer == &f.b),
        "后院里的人被叫起来回答了大厅的问题：{matrix:?}"
    );

    // `unknown` 是「我们说不出这个人站在哪」，不是「跨场景」。这个名册两个人
    // 都落了地（长安/酒馆/大厅、长安/酒馆/后院），所以一行都不该是 unknown。
    assert!(
        !matrix.iter().any(|(_, _, v)| v == "unknown"),
        "两个都落了地的观察者里冒出了 `unknown` —— 那个名字只留给位置取不到的\
         人：{matrix:?}"
    );
}

#[test]
fn a_verdict_is_attributed_to_the_observer_it_is_about() {
    // The direction, not just the presence.
    //
    // `dropped`、`full` 说的是*别人*的那句话，`own` 说的是观察者自己说的，
    // `unknown` 说的是「这个人站在哪我们说不清」。
    //
    // 只验"有没有"是验不出方向的：把 A 的判定写成关于 B 的一句话，上面每一条
    // 断言都照样过 —— 行存在、轮次存在、`dropped` 也确实在某处出现过。所以这
    // 里钉的是归属：`own` 那行必须就是观察者自己说的，跨人的那行必须不是。
    use dio_core::transcript::TranscriptStore;

    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    assert!(!sessions.is_empty(), "the conversation recorded no session");
    let turns: Vec<(String, String)> = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| (t.id.as_str().to_string(), t.speaker.as_str().to_string()))
        .collect();

    let speaker_of = |turn: &str| -> String {
        turns
            .iter()
            .find(|(id, _)| id == turn)
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| panic!("verdict recorded against {turn}, which is not a turn"))
    };

    assert!(!matrix.is_empty(), "no verdict was recorded at all");

    for (turn, observer, verdict) in &matrix {
        let speaker = speaker_of(turn);
        match verdict.as_str() {
            // The observer is the speaker. The filter never asks about this
            // pair, so the only way to get it right is to be looking at the
            // observer when the row is written.
            "own" => assert_eq!(
                &speaker, observer,
                "{observer} was handed its own verdict for {turn}, spoken by {speaker}"
            ),
            // Cross-observer: judged about the *other* character's line.
            _ => assert_ne!(
                &speaker, observer,
                "{observer} was judged on {turn}, which {speaker} said about itself"
            ),
        }
    }
}

#[test]
fn a_verdict_names_the_turn_it_is_about() {
    // The pairing, not the counting.
    //
    // `ConversationTurn` carries no id, so a verdict recorded against the
    // *wrong* turn row is a wrong record that reads exactly like a right one
    // — the count assertions above cannot see it, and every existing test of
    // `windowed_history` still passes. This is the one assertion that pairs
    // a stored verdict back to a turn that actually exists in this session's
    // transcript.
    use dio_core::transcript::TranscriptStore;

    let f = fixture();
    play(&f);

    let matrix = matrix(&f);
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let sessions = store.sessions().expect("sessions read");
    let recorded: Vec<String> = store
        .recent_turns(&sessions[0], 100)
        .expect("turns read")
        .into_iter()
        .map(|t| t.id.as_str().to_string())
        .collect();

    for (turn, _, _) in &matrix {
        assert!(
            recorded.contains(turn),
            "verdict recorded against {turn}, which is not a turn in this \
             session's transcript ({recorded:?}) — the pairing is off"
        );
    }
}
