//! `/as` 代演之后让角色接话（设置 · 通用「代演后接话」）。
//!
//! # 回归的是什么
//!
//! 安卓上的一局：小恶魔问米迦勒「我可以摸摸吗」，米迦勒答了；玩家随后
//! `/as 加百列 姐姐你疯啦？……`。打开「代演后接话」时，加百列接着用米迦勒的
//! 口气又回了一遍「想摸？」。
//!
//! 原因不是隔离：接话走的是 `/continue` 那条路，把上一句**用户话**当成本轮
//! 输入重答。那句话因此被从上下文里拿出来、放到最后当「当前输入」——请求
//! 的顺序变成「米迦勒的回答 → 加百列的代演 → 小恶魔的旧问题」，模型自然去
//! 回答那个已经答过的问题。
//!
//! # 这里钉住的
//!
//! * 代演之后的那次请求，最后一条 user 消息带的是代演那句，不是旧的用户话；
//! * 旧的用户话还在上下文里，并且排在代演那句**之前**（时间顺序不被打乱）；
//! * 多角色时先接话的是另一个角色（代演那句就是被代演者本回合说的话）；
//! * 单角色时照样有人接话（不能因为「说过了」把唯一的角色拦掉）。

use std::path::PathBuf;
use std::sync::Mutex;

use dio_app::cards::{create_card_in, IdNamespace};
use dio_app::chat::{run_chat_extracting, run_chat_multi_char, ChatArgs, PipedLines};
use dio_app::config::Settings;
use dio_core::session::position::{CharacterPosition, HealthStatus};
use dio_core::session::CharacterId;
use dio_core::transcript::TranscriptStore;
use dio_llm::{ChatModel, ChatModelError, ChatModelMetadata, ChatReply, ChatRequest, ChatRole};

const ASKED: &str = "（小心翼翼伸手）米迦勒大人的翅膀好漂亮，我可以摸摸吗？";
const AS_LINE: &str = "姐姐你疯啦？真带这只恶魔进天堂？你不怕长老院那边发疯？";

struct Fixture {
    _dir: tempfile::TempDir,
    cards: PathBuf,
    db: PathBuf,
    michael: String,
    gabriel: String,
    me: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("tempdir");
    let cards = dir.path().join("cast");
    std::fs::create_dir_all(&cards).expect("cards dir");
    let db = dir.path().join("memory.db");
    let michael = create_card_in(&cards, IdNamespace::Cast, "米迦勒", "炽天使", "天界长姐")
        .expect("cast card");
    let gabriel = create_card_in(&cards, IdNamespace::Cast, "加百列", "天使", "米迦勒的二妹")
        .expect("cast card");
    let me =
        create_card_in(&cards, IdNamespace::User, "小恶魔", "恶魔", "玩家").expect("persona card");
    Fixture {
        _dir: dir,
        cards,
        db,
        michael: michael.card.character_id.to_string(),
        gabriel: gabriel.card.character_id.to_string(),
        me: me.card.character_id.to_string(),
    }
}

/// 记下每次请求的消息（角色 + 文本），每次回一句可区分的话。
struct RecordingModel {
    metadata: ChatModelMetadata,
    seen: Mutex<Vec<Vec<(ChatRole, String)>>>,
}

impl RecordingModel {
    fn new() -> Self {
        Self {
            metadata: ChatModelMetadata {
                provider: "recording".to_owned(),
                model: "chat".to_owned(),
            },
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl ChatModel for RecordingModel {
    fn metadata(&self) -> &ChatModelMetadata {
        &self.metadata
    }

    fn reply(&self, request: &ChatRequest<'_>) -> Result<ChatReply, ChatModelError> {
        let messages: Vec<(ChatRole, String)> = request
            .messages()
            .into_iter()
            .map(|m| (m.role, m.content))
            .collect();
        let mut seen = self.seen.lock().unwrap();
        seen.push(messages);
        Ok(ChatReply {
            text: format!("（第{}句回答）", seen.len()),
            tool_calls: vec![],
        })
    }
}

#[derive(Clone)]
struct StubWriteModel;

impl dio_llm::WriteModel for StubWriteModel {
    fn metadata(&self) -> &dio_llm::WriteModelMetadata {
        Box::leak(Box::new(dio_llm::WriteModelMetadata {
            provider: "stub".to_owned(),
            model: "reading".to_owned(),
            prompt_version: dio_llm::prompt::PROMPT_VERSION,
            vocab_version: dio_llm::vocab::VOCAB_VERSION,
        }))
    }
    fn judge(
        &self,
        _r: &dio_llm::WriteRequest<'_>,
    ) -> Result<dio_llm::WriteJudgment, dio_llm::WriteModelError> {
        Err(dio_llm::WriteModelError::Transport("unused".to_owned()))
    }
    fn extract(
        &self,
        _r: &dio_llm::ExtractionRequest<'_>,
    ) -> Result<dio_llm::Extraction, dio_llm::WriteModelError> {
        Ok(dio_llm::Extraction::empty())
    }
    fn summarize(
        &self,
        _t: &[dio_core::transcript::TurnRecord],
    ) -> Result<String, dio_llm::WriteModelError> {
        Ok(String::new())
    }
    fn role_world(&self, _prompt: &str) -> Result<String, dio_llm::WriteModelError> {
        Ok("unused".to_owned())
    }
}

fn play(f: &Fixture, cast: &[&str], script: &str) -> (RecordingModel, String) {
    let mut v = vec![
        "--cards".to_owned(),
        f.cards.display().to_string(),
        "--character".to_owned(),
        cast[0].to_owned(),
        "--user".to_owned(),
        f.me.clone(),
        "--store".to_owned(),
        f.db.display().to_string(),
    ];
    let settings = Settings {
        as_triggers_reply: true,
        ..Settings::default()
    };
    let model = RecordingModel::new();
    let mut out: Vec<u8> = Vec::new();
    if cast.len() == 1 {
        let args = ChatArgs::parse(&v).expect("arguments parse");
        run_chat_extracting(
            &args,
            &settings,
            &mut PipedLines::new(script.as_bytes()),
            &mut out,
            &model,
            "stub://offline",
            None::<StubWriteModel>,
        )
        .expect("the conversation runs");
    } else {
        v.push("--characters".to_owned());
        v.push(cast.join(","));
        let args = ChatArgs::parse(&v).expect("arguments parse");
        let library = dio_app::cards::CardLibrary::load_dir(&f.cards).expect("cards load");
        let characters = cast
            .iter()
            .map(|id| {
                let id = CharacterId::try_new(*id).unwrap();
                let card = library.get(&id).expect("card").card.clone();
                (
                    id,
                    card,
                    CharacterPosition::new("", "", ""),
                    HealthStatus::Normal,
                )
            })
            .collect();
        run_chat_multi_char(
            &args,
            &settings,
            &mut PipedLines::new(script.as_bytes()),
            &mut out,
            &model,
            "stub://offline",
            None::<StubWriteModel>,
            None,
            None,
            characters,
        )
        .expect("the conversation runs");
    }
    (model, String::from_utf8_lossy(&out).into_owned())
}

/// 代演之后的第一次请求：请求序列里第一条带着代演台词的那次。
fn first_request_after_as(model: &RecordingModel, out: &str) -> Vec<(ChatRole, String)> {
    let seen = model.seen.lock().unwrap();
    seen.iter()
        .find(|messages| messages.iter().any(|(_, c)| c.contains(AS_LINE)))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no request after /as carried the line: {} requests\n{out}",
                seen.len()
            )
        })
}

fn assert_latest_is_the_as_line(messages: &[(ChatRole, String)], out: &str) {
    let (role, last) = messages
        .iter()
        .rev()
        .find(|(role, _)| *role == ChatRole::User)
        .expect("a user message");
    assert_eq!(*role, ChatRole::User);
    assert!(
        last.contains(AS_LINE),
        "the newest input after /as is not the /as line: {last:?}\n{out}"
    );
    assert!(
        !last.contains("我可以摸摸吗"),
        "the newest input after /as is the old, already-answered user line: {last:?}\n{out}"
    );

    //  旧的用户话还在，并且在代演那句之前。
    let asked_at = messages
        .iter()
        .position(|(_, c)| c.contains("我可以摸摸吗"))
        .unwrap_or_else(|| panic!("the earlier user line vanished from context: {messages:?}"));
    let as_at = messages
        .iter()
        .position(|(_, c)| c.contains(AS_LINE))
        .expect("the /as line is in the request");
    assert!(
        asked_at < as_at,
        "the earlier user line was moved after the /as line: {messages:?}"
    );
}

#[test]
fn after_as_the_reply_answers_the_as_line_not_the_old_question() {
    let f = fixture();
    let script = format!("{ASKED}\n/as {} {AS_LINE}\n/quit\n", f.gabriel);
    let (model, out) = play(&f, &[&f.michael, &f.gabriel], &script);

    let messages = first_request_after_as(&model, &out);
    assert_latest_is_the_as_line(&messages, &out);

    //  多角色时，代演那句就是加百列本回合说的话：先接话的是别人。
    let store = dio_store::SqliteCharacterMemoryRepository::open(&f.db).expect("store reopens");
    let session = store
        .sessions()
        .expect("sessions")
        .into_iter()
        .next()
        .expect("a session");
    let turns = store.recent_turns(&session, 50).expect("turns");
    let as_at = turns
        .iter()
        .position(|t| t.body == AS_LINE)
        .unwrap_or_else(|| panic!("the /as line is not on disk: {out}"));
    let next = turns
        .get(as_at + 1)
        .unwrap_or_else(|| panic!("nobody answered after /as: {out}"));
    assert_ne!(
        next.speaker.as_str(),
        f.gabriel,
        "the character just played by /as answered first: {out}"
    );
}

#[test]
fn after_as_a_lone_character_still_answers() {
    let f = fixture();
    let script = format!("{ASKED}\n/as {} {AS_LINE}\n/quit\n", f.gabriel);
    let (model, out) = play(&f, &[&f.gabriel], &script);

    assert_eq!(
        model.seen.lock().unwrap().len(),
        2,
        "one answer to the question, one after /as: {out}"
    );
    let messages = first_request_after_as(&model, &out);
    assert_latest_is_the_as_line(&messages, &out);
}
