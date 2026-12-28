//! ABI 层的测试：用一个脚本化的引擎代替模型，走真实的 `ChatSession` 驱动、
//! 真实的行协议解析，断言宿主从 JSON 里看到的东西。不开网络。

use std::ffi::{CStr, CString};
use std::io::Write;
use std::ptr;
use std::time::Duration;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::Spoken;
use dio_app::chat_session::{ChatSession, ChatSessionRequest, SessionChoice};
use dio_app::config::Settings;
use diorama::{
    dio_engine_free, dio_engine_poll, dio_engine_send, dio_engine_start, dio_protocol_version,
    dio_string_free, dio_version, DioEngine, PROTOCOL_VERSION,
};
use serde_json::Value;

const WAIT: Duration = Duration::from_secs(20);

struct Cast {
    _dir: tempfile::TempDir,
    cards: String,
    me: String,
    user: String,
}

fn cast() -> Cast {
    let dir = tempfile::tempdir().unwrap();
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).unwrap();
    let me = create_card_in(&cards, IdNamespace::Cast, "Clerk", "human", "a clerk")
        .unwrap()
        .card
        .character_id
        .to_string();
    let user = create_card_in(&cards, IdNamespace::User, "Guest", "human", "the player")
        .unwrap()
        .card
        .character_id
        .to_string();
    Cast {
        cards: cards.display().to_string(),
        _dir: dir,
        me,
        user,
    }
}

/// 回声引擎：每读到一行，按真实引擎的协议写一回合。
fn echo_engine(c: &Cast) -> DioEngine {
    let me = c.me.clone();
    let request = ChatSessionRequest {
        cards_dir: c.cards.clone(),
        user: c.user.clone(),
        character: None,
        characters: vec![c.me.clone()],
        store: None,
        session: SessionChoice::New,
        window: None,
        dump: None,
        dump_chat: None,
        settings: Settings::default(),
    };
    let (session, stream) = ChatSession::start_with(request, move |_, _, source, out, _| {
        writeln!(out, "session:    story_00000001  (new story)").unwrap();
        let mut n = 0;
        while let Spoken::Line(line) = source
            .next_line("> ", out)
            .map_err(|e| dio_app::AppError::Io(e.to_string()))?
        {
            n += 1;
            writeln!(out, "@busy 1").unwrap();
            writeln!(out, "@speaker {me} 轮到店员").unwrap();
            writeln!(out, "@phase {me} neutral compose").unwrap();
            writeln!(out, "@turn turn_{n}").unwrap();
            writeln!(out, "@scene 冥界/渡口/石阶").unwrap();
            writeln!(out, "[Clerk] 听到了：{line}\n第二行").unwrap();
            writeln!(out, "@busy 0").unwrap();
        }
        Ok(n)
    })
    .unwrap();
    DioEngine::new(session, stream)
}

fn next(engine: &DioEngine) -> Value {
    engine.poll(WAIT).expect("an event before the timeout")
}

fn next_of(engine: &DioEngine, kind: &str) -> Value {
    loop {
        let v = next(engine);
        if v["type"] == kind {
            return v;
        }
    }
}

#[test]
fn a_round_comes_back_as_typed_events() {
    let c = cast();
    let engine = echo_engine(&c);

    assert_eq!(next_of(&engine, "session")["session_id"], "story_00000001");
    assert_eq!(engine.send(r#"{"type":"say","text":"你好"}"#)["ok"], true);

    assert_eq!(next_of(&engine, "busy")["busy"], true);
    let speaker = next_of(&engine, "speaker");
    assert_eq!(speaker["speaker_id"], c.me.as_str());
    assert_eq!(speaker["reason"], "轮到店员");
    assert_eq!(next_of(&engine, "phase")["kind"], "compose");

    // 回复要等到下一条协议行才算收齐，所以它排在 `busy:false` 前面，而且带着
    // 续行、turn 和地点。
    let reply = next(&engine);
    assert_eq!(reply["type"], "reply", "{reply}");
    assert_eq!(reply["text"], "听到了：你好\n第二行");
    assert_eq!(reply["speaker_id"], c.me.as_str());
    assert_eq!(reply["speaker_name"], "Clerk");
    assert_eq!(reply["turn_id"], "turn_1");
    assert_eq!(reply["scene"], "冥界/渡口/石阶");
    assert_eq!(next(&engine)["busy"], false);

    assert_eq!(engine.send(r#"{"type":"end_input"}"#)["ok"], true);
    let ended = next_of(&engine, "ended");
    assert_eq!(ended["reason"], "finished");
    assert_eq!(ended["recorded_turns"], 1);
    assert!(
        engine.poll(Duration::from_millis(50)).is_none(),
        "nothing after ended"
    );
}

#[test]
fn bad_commands_are_answered_not_crashed() {
    let c = cast();
    let engine = echo_engine(&c);
    assert_eq!(engine.send("not json")["error"]["code"], "bad_command");
    assert_eq!(
        engine.send(r#"{"type":"fly"}"#)["error"]["code"],
        "unknown_command"
    );
    assert_eq!(
        engine.send(r#"{"type":"say"}"#)["error"]["code"],
        "bad_command"
    );
    assert_eq!(
        engine.send(r#"{"type":"say","text":"a\nb"}"#)["error"]["code"],
        "bad_command"
    );
    engine.send(r#"{"type":"end_input"}"#);
}

#[test]
fn cancel_ends_the_conversation() {
    let c = cast();
    let engine = echo_engine(&c);
    assert_eq!(engine.send(r#"{"type":"cancel"}"#)["ok"], true);
    assert_eq!(next_of(&engine, "ended")["reason"], "cancelled");
    assert_eq!(
        engine.send(r#"{"type":"say","text":"x"}"#)["error"]["code"],
        "closed"
    );
}

#[test]
fn the_c_surface_reports_versions_and_start_errors() {
    unsafe {
        let v = CStr::from_ptr(dio_version()).to_str().unwrap();
        assert!(!v.is_empty());
        assert_eq!(dio_protocol_version(), PROTOCOL_VERSION);

        // 协议版本对不上：拒绝开局，错误 JSON 写进 error_out。
        let req =
            CString::new(r#"{"protocol":99,"cards_dir":"/x","user":"user_00000001"}"#).unwrap();
        let mut err = ptr::null_mut();
        let engine = dio_engine_start(req.as_ptr(), &mut err);
        assert!(engine.is_null());
        assert!(!err.is_null());
        let text: Value = serde_json::from_str(CStr::from_ptr(err).to_str().unwrap()).unwrap();
        assert_eq!(text["error"]["code"], "start_failed");
        assert!(text["error"]["message"]
            .as_str()
            .unwrap()
            .contains("protocol 99"));
        dio_string_free(err);

        // 不认识的字段同样拒绝：拼错的键不能被悄悄忽略。
        let req = CString::new(
            r#"{"protocol":0,"cards_dir":"/x","user":"user_00000001","charcters":[]}"#,
        )
        .unwrap();
        let mut err = ptr::null_mut();
        assert!(dio_engine_start(req.as_ptr(), &mut err).is_null());
        dio_string_free(err);

        // NULL 句柄：回错误，不崩。
        let cmd = CString::new(r#"{"type":"cancel"}"#).unwrap();
        let out = dio_engine_send(ptr::null_mut(), cmd.as_ptr());
        let v: Value = serde_json::from_str(CStr::from_ptr(out).to_str().unwrap()).unwrap();
        assert_eq!(v["error"]["code"], "bad_handle");
        dio_string_free(out);
        assert!(dio_engine_poll(ptr::null_mut(), 0).is_null());
        dio_engine_free(ptr::null_mut());
    }
}
