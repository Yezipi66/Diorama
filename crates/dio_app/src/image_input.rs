//! 图片输入：决定「这次请求带哪些图」，并把它们读成可以发出去的样子。
//!
//! # 两条判据，一个设置
//!
//! 用户轮（默认）与角色轮，取所选那一种。两者都只在**已经通过可见性过滤**的
//! 发言集合上工作 —— 判「谁能看」是上游 `judge_turns` 的事，这里只判「愿意为
//! 它再付几次钱」。
//!
//! 为什么需要第二道闸：一条中文台词约 35 token，20 轮窗口的纯文本合计约 1700；
//! 而一张 4K 图在 OpenAI `high` 档约 1445 token、在 Claude 约 1500 —— 一张图
//! 等于四十条台词。窗口放五张图，输入就从 1700 涨到 9000。
//!
//! # 上限不用单独取小值
//!
//! 更早的发言已经被窗口裁掉，图片跟着发言走，所以「角色窗口 20 轮、图片设置
//! 50 轮」的实际效果就是 20 轮。写一段 `min()` 反而要重复实现窗口的动态计算
//! （`keep` 随静默惩罚每轮变），迟早与窗口分叉。

use std::collections::HashMap;
use std::path::Path;

use dio_core::memory::SourceType;
use dio_core::session::CharacterId;
use dio_core::transcript::{TurnAttachment, TurnRecord};
use dio_llm::ImagePart;

use crate::config::{ImageReplayMode, Settings};

/// 一次请求的图片重发配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplayConfig {
    /// 按哪种轮次算。
    pub mode: ImageReplayMode,
    /// 保留多少轮以内的图；`0` 表示不重发历史图。
    pub rounds: usize,
}

impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            mode: ImageReplayMode::UserRounds,
            rounds: 5,
        }
    }
}

impl ReplayConfig {
    /// 从盘上的设置读。**唯一来源**：设置页写哪里，这里就读哪里。
    ///
    /// 早先这里读进程环境变量，而设置页写的是 `env.conf` 文件 —— 两者不同步，
    /// 改了设置要重启才生效，甚至重启也不生效（新进程从文件读，而 `from_env`
    /// 读的是父进程继承的环境）。设置是这个值的唯一真相。
    #[must_use]
    pub fn from_settings(settings: &Settings) -> Self {
        Self {
            mode: settings.image_replay_mode,
            rounds: settings.image_replay_rounds,
        }
    }
}

/// 挑出这次请求要带的图：`(第几条 user 消息, 该条带的图)`，序号从 0 数。
///
/// `turns` 必须与组装结果是**同一个过滤后的序列、同一个顺序**（`chat.rs` 里
/// `without_answering_turn` 之后的那一串）。序号对不上，图就会挂到别人的话上。
#[must_use]
pub fn pick_replay(
    turns: &[TurnRecord],
    character: &CharacterId,
    config: ReplayConfig,
    attachments: &HashMap<String, Vec<TurnAttachment>>,
) -> Vec<(usize, Vec<TurnAttachment>)> {
    if config.rounds == 0 {
        return Vec::new();
    }
    let floor = character_floor(turns, character, config.rounds);
    let latest_user_round = turns
        .iter()
        .filter(|t| t.speaker.is_user())
        .map(|t| t.user_round)
        .max();

    let mut out: Vec<(usize, Vec<TurnAttachment>)> = Vec::new();
    let mut user_index = 0usize;
    for turn in turns {
        let is_user = turn.speaker.is_user();
        if is_user {
            let in_range = match config.mode {
                ImageReplayMode::UserRounds => latest_user_round.is_some_and(|latest| {
                    // 含最后一条：差 0 表示「就是最近这一轮」。
                    latest.saturating_sub(turn.user_round) < config.rounds as u64
                }),
                ImageReplayMode::CharacterRounds => turn.seq >= floor,
            };
            if in_range {
                if let Some(images) = attachments.get(turn.id.as_str()) {
                    if !images.is_empty() {
                        out.push((user_index, images.clone()));
                    }
                }
            }
        }
        if is_user {
            user_index += 1;
        }
    }
    out
}

/// 角色轮模式的水位线：该角色倒数第 `rounds` 条发言的 `seq`。
///
/// **不能用 `actor_round` 相减** —— 它记的是那一行说话人的计数，玩家发言那一行
/// 存的是玩家的条数，两者相减没有意义。
fn character_floor(turns: &[TurnRecord], character: &CharacterId, rounds: usize) -> u64 {
    let mut own: Vec<u64> = turns
        .iter()
        .filter(|t| &t.speaker == character && t.kind == SourceType::CharacterMessage)
        .map(|t| t.seq)
        .collect();
    own.sort_unstable();
    let keep_from = own.len().saturating_sub(rounds);
    own.get(keep_from).copied().unwrap_or(0)
}

/// 把附件读成可发送的图片；读不到的整张丢掉并记下原因。
///
/// 丢掉而不是发一张「附件不可用」的假图：模型看不见图就会按文本猜，而文本里
/// 写着「看看这张」—— 那比没有图更糟。调用方负责把这个事实告诉用户（本函数
/// 只返回成功的那部分与失败清单）。
pub fn read_images(root: &Path, items: &[TurnAttachment]) -> (Vec<ImagePart>, Vec<String>) {
    let mut images = Vec::new();
    let mut failures = Vec::new();
    for attachment in items {
        let path = root.join(&attachment.path);
        match std::fs::read(&path) {
            Ok(bytes) => images.push(ImagePart::new(
                attachment.media_type.clone(),
                crate::base64::encode(&bytes),
            )),
            Err(e) => failures.push(format!("{}：{e}", attachment.path)),
        }
    }
    (images, failures)
}

/// 一张已经落到磁盘上的图：路径是相对 store 根的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedImage {
    /// 相对 store 根目录的路径，直接可以写进 `turn_attachments.path`。
    pub path: String,
    /// 内容哈希（小写 hex），路径的主干就是它。
    pub sha256: String,
    /// MIME 类型，白名单内的那一个。
    pub media_type: String,
    /// 像素宽（前端读出来的；未知为 0）。
    pub width: u32,
    /// 像素高。
    pub height: u32,
}

/// 把一张图写进世界目录，返回它的元数据。
///
/// - **文件名是内容哈希**：同一张图贴两次不占两份空间，也让「这份文件还是原来
///   那份吗」能核对。
/// - **路径基准是 store 根目录**：与组装读图、删世界清文件用的是同一个根。
/// - **不设大小上限**：能传多大由对方的 endpoint 与模型决定，软件不拦（owner 定）。
///   空内容仍然拒收 —— 那是坏数据，不是「很大的图」。
pub fn stage(
    root: &Path,
    session: &str,
    bytes: &[u8],
    media_type: &str,
    width: u32,
    height: u32,
) -> Result<StagedImage, String> {
    if bytes.is_empty() {
        return Err("图片内容为空".to_string());
    }
    let extension = match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        other => return Err(format!("不支持的类型：{other}")),
    };
    // 会话 id 会拼进路径，必须挡在目录之外 —— 一个带 `../` 的 id 会把别人的图写到别处。
    if session.is_empty()
        || !session
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("非法的会话 id：{session}"));
    }

    let sha256 = {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(bytes);
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let relative = format!("attachments/{session}/{sha256}.{extension}");
    let absolute = root.join(&relative);
    if !absolute.exists() {
        if let Some(parent) = absolute.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create the attachment directory: {e}"))?;
        }
        std::fs::write(&absolute, bytes).map_err(|e| format!("cannot write the image: {e}"))?;
    }

    Ok(StagedImage {
        path: relative,
        sha256,
        media_type: media_type.to_string(),
        width,
        height,
    })
}

/// [`stage`] 的 base64 入口：前端手里是 data URL 里那一段，不是字节。
///
/// 解码放在这里而不是调用方：base64 严格校验的规则只有一份，前端也没有理由
/// 自己解一遍再传字节数组（那样一次几 MB 的数组要穿过 IPC）。
pub fn stage_base64(
    root: &Path,
    session: &str,
    data_base64: &str,
    media_type: &str,
    width: u32,
    height: u32,
) -> Result<StagedImage, String> {
    let bytes = crate::base64::decode(data_base64)?;
    stage(root, session, &bytes, media_type, width, height)
}

/// 把一张已经落盘的图读成 data URL，供界面显示。
///
/// 前端懒加载：一屏十几张图不该在历史 JSON 里跟着十几份 base64。类型从扩展名
/// 推断 —— 路径是后端自己写的，扩展名与 `media_type` 一一对应。
pub fn data_url(root: &Path, relative: &str) -> Result<String, String> {
    let media = match relative.rsplit('.').next() {
        Some("png") => "image/png",
        Some("jpg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => return Err(format!("不是已知的图片类型：{relative}")),
    };
    let bytes = std::fs::read(root.join(relative)).map_err(|e| format!("读取图片失败：{e}"))?;
    Ok(format!(
        "data:{media};base64,{}",
        crate::base64::encode(&bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dio_core::session::SessionId;
    use dio_core::transcript::{NewAttachment, NewTurn, TranscriptStore};
    use dio_store::SqliteCharacterMemoryRepository;
    use tempfile::tempdir;

    const SESSION: &str = "story_00000001";
    const CHAR: &str = "char_00000001";
    const USER: &str = "user_00000001";

    fn repo() -> (SqliteCharacterMemoryRepository, tempfile::TempDir) {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("memory.db");
        (
            SqliteCharacterMemoryRepository::open(&path).expect("store"),
            dir,
        )
    }

    fn say(
        repo: &mut SqliteCharacterMemoryRepository,
        who: &str,
        kind: SourceType,
        body: &str,
    ) -> String {
        repo.append_turn(
            NewTurn::new(SessionId::new(SESSION), CharacterId::new(who), kind, body).expect("turn"),
        )
        .expect("append")
        .as_str()
        .to_owned()
    }

    fn attach(repo: &mut SqliteCharacterMemoryRepository, turn: &str, name: &str) {
        repo.attach_to_turn(
            &dio_core::transcript::TurnId::new(turn),
            &[NewAttachment {
                path: format!("attachments/{SESSION}/{name}"),
                sha256: name.to_string(),
                media_type: "image/png".to_string(),
                width: 1,
                height: 1,
            }],
        )
        .expect("attach");
    }

    fn turns(repo: &SqliteCharacterMemoryRepository) -> Vec<TurnRecord> {
        repo.recent_turns(&SessionId::new(SESSION), 50)
            .expect("turns")
    }

    fn map(
        repo: &SqliteCharacterMemoryRepository,
        turns: &[TurnRecord],
    ) -> HashMap<String, Vec<TurnAttachment>> {
        let ids: Vec<_> = turns.iter().map(|t| t.id.clone()).collect();
        repo.attachments_for_turns(&ids).expect("attachments")
    }

    /// 用户轮模式：只带最近 N 轮里用户发言的图。
    #[test]
    fn user_rounds_keep_only_the_recent_window() {
        let (mut r, _dir) = repo();
        // 七轮，每轮用户一句话带一张图。
        let mut ids = Vec::new();
        for i in 0..7 {
            let id = say(&mut r, USER, SourceType::UserMessage, &format!("第 {i} 句"));
            attach(&mut r, &id, &format!("{i}.png"));
            ids.push(id);
            say(&mut r, CHAR, SourceType::CharacterMessage, "嗯。");
        }
        let all = turns(&r);
        let attachments = map(&r, &all);
        let picked = pick_replay(
            &all,
            &CharacterId::new(CHAR),
            ReplayConfig {
                mode: ImageReplayMode::UserRounds,
                rounds: 5,
            },
            &attachments,
        );
        // 7 条用户发言里最近 5 条带图：序号 2..6。
        assert_eq!(
            picked.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![2, 3, 4, 5, 6]
        );
    }

    /// `rounds = 0`：一条历史图都不带（只发当前轮）。
    #[test]
    fn zero_rounds_means_no_history_images() {
        let (mut r, _dir) = repo();
        let id = say(&mut r, USER, SourceType::UserMessage, "一句");
        attach(&mut r, &id, "a.png");
        let all = turns(&r);
        let picked = pick_replay(
            &all,
            &CharacterId::new(CHAR),
            ReplayConfig {
                mode: ImageReplayMode::UserRounds,
                rounds: 0,
            },
            &map(&r, &all),
        );
        assert!(picked.is_empty());
    }

    /// 角色轮模式：沉默很久的角色，范围按他自己最近 N 次开口算，不受用户轮限制。
    #[test]
    fn character_rounds_measure_the_characters_own_lines() {
        let (mut r, _dir) = repo();
        // 角色先说一句，然后用户连说 6 句（角色一句没说），最后角色再说一句。
        say(&mut r, CHAR, SourceType::CharacterMessage, "开头。");
        let mut ids = Vec::new();
        for i in 0..6 {
            let id = say(&mut r, USER, SourceType::UserMessage, &format!("第 {i} 句"));
            attach(&mut r, &id, &format!("{i}.png"));
            ids.push(id);
        }
        say(&mut r, CHAR, SourceType::CharacterMessage, "我还在。");

        let all = turns(&r);
        let attachments = map(&r, &all);
        // 用户轮 5 只留最后 5 条；角色轮 5 覆盖他全部两句之间，所以也是 6 条里的全部。
        let by_user = pick_replay(
            &all,
            &CharacterId::new(CHAR),
            ReplayConfig {
                mode: ImageReplayMode::UserRounds,
                rounds: 5,
            },
            &attachments,
        );
        let by_character = pick_replay(
            &all,
            &CharacterId::new(CHAR),
            ReplayConfig {
                mode: ImageReplayMode::CharacterRounds,
                rounds: 5,
            },
            &attachments,
        );
        assert_eq!(by_user.len(), 5, "用户轮 5：只剩最后五句");
        assert_eq!(
            by_character.len(),
            6,
            "角色轮 5：他自己只说过两句，中间六句全在他的范围内"
        );
    }

    /// 没有附件的发言不产生条目 —— 序号仍然按 user 消息数推进。
    #[test]
    fn a_plain_line_advances_the_index_without_emitting() {
        let (mut r, _dir) = repo();
        let first = say(&mut r, USER, SourceType::UserMessage, "第一句");
        attach(&mut r, &first, "a.png");
        say(&mut r, USER, SourceType::UserMessage, "第二句（没图）");
        let third = say(&mut r, USER, SourceType::UserMessage, "第三句");
        attach(&mut r, &third, "c.png");

        let all = turns(&r);
        let picked = pick_replay(
            &all,
            &CharacterId::new(CHAR),
            ReplayConfig {
                mode: ImageReplayMode::UserRounds,
                rounds: 5,
            },
            &map(&r, &all),
        );
        assert_eq!(
            picked.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![0, 2],
            "没图的那条不产出，但序号不能塌陷"
        );
    }

    /// 落盘：路径在世界目录下，文件名是内容哈希。
    #[test]
    fn staging_writes_the_image_under_the_session() {
        let dir = tempdir().expect("dir");
        let staged = stage(
            dir.path(),
            "story_00000001",
            &[1, 2, 3],
            "image/png",
            640,
            480,
        )
        .expect("stage");
        assert_eq!(staged.width, 640);
        assert!(
            staged.path.starts_with("attachments/story_00000001/"),
            "{}",
            staged.path
        );
        assert!(staged.path.ends_with(".png"));
        assert!(dir.path().join(&staged.path).exists(), "文件真的写下去了");

        // 同一张图再贴一次：同一个路径，不写第二份。
        let again = stage(
            dir.path(),
            "story_00000001",
            &[1, 2, 3],
            "image/png",
            640,
            480,
        )
        .expect("stage");
        assert_eq!(again.path, staged.path);
    }

    #[test]
    fn staging_refuses_a_session_that_could_climb_out_of_the_directory() {
        let dir = tempdir().expect("dir");
        assert!(stage(dir.path(), "../elsewhere", &[1], "image/png", 1, 1).is_err());
        assert!(stage(dir.path(), "a/b", &[1], "image/png", 1, 1).is_err());
    }

    #[test]
    fn staging_refuses_a_type_outside_the_whitelist() {
        let dir = tempdir().expect("dir");
        assert!(stage(dir.path(), "story_00000001", &[1], "image/svg+xml", 1, 1).is_err());
        assert!(stage(dir.path(), "story_00000001", &[], "image/png", 1, 1).is_err());
    }

    /// 落盘后的图能读回 data URL，类型按扩展名给。
    #[test]
    fn a_staged_image_reads_back_as_a_data_url() {
        let dir = tempdir().expect("dir");
        let staged = stage(
            dir.path(),
            "story_00000001",
            &[0u8, 1, 2, 3],
            "image/png",
            1,
            1,
        )
        .expect("stage");
        let url = data_url(dir.path(), &staged.path).expect("read");
        assert!(url.starts_with("data:image/png;base64,"), "{url}");
        assert_eq!(
            url,
            format!(
                "data:image/png;base64,{}",
                crate::base64::encode(&[0u8, 1, 2, 3])
            )
        );
    }

    /// 读文件失败时返回失败清单，而不是发一张空图。
    #[test]
    fn a_missing_file_is_reported_not_sent() {
        let dir = tempdir().expect("dir");
        let items = vec![TurnAttachment {
            turn: dio_core::transcript::TurnId::new("t1"),
            ordinal: 0,
            path: "attachments/missing.png".to_string(),
            sha256: "x".to_string(),
            media_type: "image/png".to_string(),
            width: 1,
            height: 1,
        }];
        let (images, failures) = read_images(dir.path(), &items);
        assert!(images.is_empty());
        assert_eq!(failures.len(), 1);
    }

    /// 读得到时编码成 base64，media_type 原样带出。
    #[test]
    fn an_existing_file_becomes_an_image_part() {
        let dir = tempdir().expect("dir");
        let rel = "attachments/a.png";
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        std::fs::write(&path, [0u8, 1, 2, 3]).expect("write");

        let (images, failures) = read_images(
            dir.path(),
            &[TurnAttachment {
                turn: dio_core::transcript::TurnId::new("t1"),
                ordinal: 0,
                path: rel.to_string(),
                sha256: "x".to_string(),
                media_type: "image/png".to_string(),
                width: 1,
                height: 1,
            }],
        );
        assert!(failures.is_empty());
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].media_type, "image/png");
        assert_eq!(
            images[0].data_base64,
            crate::base64::encode(&[0u8, 1, 2, 3])
        );
    }
}
