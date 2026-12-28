//! Turning the ambient environment into a [`Hub`].
//!
//! # Why this is a separate layer
//!
//! `dio_llm`'s backends are forbidden from reading the environment: their
//! behaviour must be fully determined by injected configuration, or a test can
//! pass on one machine and fail on another for reasons nothing in the test
//! mentions. That rule needs somewhere for the reading to actually happen, and
//! this is it — the composition root, the one place allowed to look outward.
//!
//! # Why [`Settings`] exists instead of just reading env inline
//!
//! The process environment is global mutable state, and `cargo test` runs tests
//! in threads of one process. A test that sets `DIORAMA_WRITE_MODEL` to assert
//! one thing would corrupt any test reading it concurrently — the classic
//! intermittent failure that gets "fixed" with `--test-threads=1` and hides
//! real races forever.
//!
//! So the ambient read is confined to two wrappers around
//! [`Settings::from_lookup`] — which holds the rules but consults only the
//! lookup it is handed — and everything below them takes a plain [`Settings`]
//! value. [`Settings::from_env`] consults the process environment and is what
//! tests and the parity checks use; [`Settings::from_files`] consults
//! [`EnvConf`] first and is what a human actually runs. Tests construct a
//! `Settings` directly, hand a lookup closure to `from_lookup`, and never touch
//! the environment at all.
//!
//! # Why there is a second wrapper at all
//!
//! The settings page writes `<config root>/env.conf`; until [`EnvConf`] existed
//! the only reader of that file was the Tauri crate, which fed it to
//! [`Settings::from_lookup`] through a hand-written list of names. Everything
//! outside that list — the CLI, `doctor`, and every knob read with
//! `std::env::var` — silently saw only the process environment, so the same
//! world resolved to two different configurations depending on which door you
//! came in through, and neither door reported the disagreement.

use std::path::{Path, PathBuf};
use std::time::Duration;

use dio_core::divergence::DivergenceConfig;
use dio_llm::hub::ChainKeyStore;
use dio_llm::{Endpoint, Hub, HubError, Role};

/// Endpoint used when nothing is configured: a local Ollama, OpenAI-compatible.
///
/// A local default is deliberate. The write gate should be *runnable* the
/// moment someone clones the repo and has Ollama up, with no key, no account,
/// and no traffic leaving the machine.
pub const DEFAULT_WRITE_ENDPOINT: &str = "http://127.0.0.1:11434/v1";

/// Model used when nothing is configured.
pub const DEFAULT_WRITE_MODEL: &str = "qwen3:8b";

/// Environment variable overriding [`DEFAULT_WRITE_ENDPOINT`].
pub const ENV_WRITE_ENDPOINT: &str = "DIORAMA_WRITE_ENDPOINT";

/// Environment variable overriding [`DEFAULT_WRITE_MODEL`].
pub const ENV_WRITE_MODEL: &str = "DIORAMA_WRITE_MODEL";

/// Environment variable overriding the per-request timeout, in whole seconds.
pub const ENV_WRITE_TIMEOUT_SECS: &str = "DIORAMA_WRITE_TIMEOUT_SECS";

/// Endpoint used for the conversation role when nothing is configured.
///
/// The same local gateway as the write role, and local for the same reason.
/// It is a **separate setting** rather than a reuse of
/// [`DEFAULT_WRITE_ENDPOINT`] because these two roles are the first thing
/// anybody splits: a small fast model judging candidate memories while a
/// larger one does the talking is the ordinary arrangement, not the exotic
/// one.
pub const DEFAULT_CHAT_ENDPOINT: &str = "http://127.0.0.1:11434/v1";

/// Model used for the conversation role when nothing is configured.
pub const DEFAULT_CHAT_MODEL: &str = "qwen3:8b";

/// Environment variable overriding [`DEFAULT_CHAT_ENDPOINT`].
pub const ENV_CHAT_ENDPOINT: &str = "DIORAMA_CHAT_ENDPOINT";

/// Environment variable overriding [`DEFAULT_CHAT_MODEL`].
pub const ENV_CHAT_MODEL: &str = "DIORAMA_CHAT_MODEL";

/// Environment variable overriding the chat role's per-request timeout,
/// in whole seconds.
pub const ENV_CHAT_TIMEOUT_SECS: &str = "DIORAMA_CHAT_TIMEOUT_SECS";

/// Per-request timeout for the conversation role when nothing is configured.
///
/// Six times the hub's generic `DEFAULT_TIMEOUT`, and the gap is the whole
/// point. That default was sized for the write role: a background judgment
/// nobody is waiting on, which may be abandoned without any visible loss. A
/// reply is the opposite — somebody is sitting in front of the terminal — and
/// the endpoint this workspace ships pointing at is a **local** model, where the
/// first request of a session also pays to load the weights off disk.
///
/// Twenty seconds is long enough to look reasonable and short enough to fire on
/// a perfectly healthy setup, and a timeout that fires on success is worse than
/// no timeout at all: it teaches the user that the feature is broken.
pub const DEFAULT_CHAT_TIMEOUT: Duration = Duration::from_secs(120);

/// Environment variable choosing whether the conversation model may think.
///
/// `on` leaves the provider's own behaviour alone; anything else, including
/// unset, asks it to skip its reasoning trace. See [`Settings::chat_thinking`].
pub const ENV_CHAT_THINKING: &str = "DIORAMA_CHAT_THINKING";

/// `on` lets the card lane (AI 生成角色、AI 建世界、选角) think; unset asks it
/// not to, as before. See [`Settings::card_thinking`].
pub const ENV_CARD_THINKING: &str = "DIORAMA_CARD_THINKING";
/// 「重写回复」一次给几条候选。`0` 表示不自动生成。
pub const ENV_REPLY_CANDIDATES: &str = "DIORAMA_REPLY_CANDIDATES";
/// 打开重写面板时是否立刻生成候选。
pub const ENV_REPLY_AUTOGEN: &str = "DIORAMA_REPLY_AUTOGEN";
/// 出厂条数：三个选择，够看出方向上的差别，又不至于让人挑花眼。
pub const DEFAULT_REPLY_CANDIDATES: usize = 3;
/// 历史图片按哪种轮次重发。
pub const ENV_IMAGE_REPLAY_MODE: &str = "DIORAMA_IMAGE_REPLAY_MODE";
/// 保留多少轮以内的图；`0` 表示只发当前轮。
pub const ENV_IMAGE_REPLAY_ROUNDS: &str = "DIORAMA_IMAGE_REPLAY_ROUNDS";
/// 出厂轮数：5 轮的下限式过滤。
pub const DEFAULT_IMAGE_REPLAY_ROUNDS: usize = 5;

/// 对话回复是否走 SSE 流式；`0`/`1`。
pub const ENV_CHAT_STREAMING: &str = "DIORAMA_CHAT_STREAMING";
/// 对话通道采样参数：未配置时不发送。
pub const ENV_CHAT_TEMPERATURE: &str = "DIORAMA_CHAT_TEMPERATURE";
/// 对话通道 top_p。
pub const ENV_CHAT_TOP_P: &str = "DIORAMA_CHAT_TOP_P";
/// 对话通道单次回复的 token 上限。
pub const ENV_CHAT_MAX_TOKENS: &str = "DIORAMA_CHAT_MAX_TOKENS";
/// 写作通道 temperature。
pub const ENV_WRITE_TEMPERATURE: &str = "DIORAMA_WRITE_TEMPERATURE";
/// 写作通道 top_p。
pub const ENV_WRITE_TOP_P: &str = "DIORAMA_WRITE_TOP_P";
/// 写作通道 token 上限。
pub const ENV_WRITE_MAX_TOKENS: &str = "DIORAMA_WRITE_MAX_TOKENS";
/// 导演通道 temperature。
pub const ENV_DIRECTOR_TEMPERATURE: &str = "DIORAMA_DIRECTOR_TEMPERATURE";
/// 导演通道 top_p。
pub const ENV_DIRECTOR_TOP_P: &str = "DIORAMA_DIRECTOR_TOP_P";
/// 导演通道 token 上限。
pub const ENV_DIRECTOR_MAX_TOKENS: &str = "DIORAMA_DIRECTOR_MAX_TOKENS";
/// 状态通道 temperature。
pub const ENV_STATE_TEMPERATURE: &str = "DIORAMA_STATE_TEMPERATURE";
/// 状态通道 top_p。
pub const ENV_STATE_TOP_P: &str = "DIORAMA_STATE_TOP_P";
/// 状态通道 token 上限。
pub const ENV_STATE_MAX_TOKENS: &str = "DIORAMA_STATE_MAX_TOKENS";
/// 造卡通道 temperature。
pub const ENV_CARD_TEMPERATURE: &str = "DIORAMA_CARD_TEMPERATURE";
/// 造卡通道 top_p。
pub const ENV_CARD_TOP_P: &str = "DIORAMA_CARD_TOP_P";
/// 造卡通道 token 上限。
pub const ENV_CARD_MAX_TOKENS: &str = "DIORAMA_CARD_MAX_TOKENS";

/// 采样设置解析：留空/非法一律 `None`（不发字段），范围按服务端惯例约束。
fn parse_temperature(raw: Option<String>) -> Option<f32> {
    raw.and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.0..=2.0).contains(v))
}
fn parse_top_p(raw: Option<String>) -> Option<f32> {
    raw.and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
}
fn parse_max_tokens(raw: Option<String>) -> Option<u32> {
    raw.and_then(|v| v.parse::<u32>().ok()).filter(|v| *v > 0)
}

/// Environment variable overriding [`Settings::card_tool_enabled`].
///
/// `true` (the default) advertises the chat LLM's `request_card_generation`
/// tool; `false` removes it from both the prompt and the native tool list.
pub const ENV_CARD_TOOL_ENABLED: &str = "DIORAMA_CARD_TOOL_ENABLED";

/// Environment variable overriding [`Settings::state_enabled`].
///
/// 「状态」一路的启用开关（2026-12-12）。缺键 = 开；只有精确的 `false` 才关。
/// 关掉后连接配置原样保留，只是不再结算世界状态（/heal /move 照常可用）。
pub const ENV_STATE_ENABLED: &str = "DIORAMA_STATE_ENABLED";

/// Environment variable overriding [`Settings::director_enabled`].
///
/// 「导演」一路的启用开关，读法同 [`ENV_STATE_ENABLED`]。关掉后按名单轮流发言。
pub const ENV_DIRECTOR_ENABLED: &str = "DIORAMA_DIRECTOR_ENABLED";

/// 导演接口的两种形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectorApiKind {
    /// OpenAI 兼容的对话接口：模型读提示词、写出角色 ID 或调用工具。
    Chat,
    /// 决策接口（`POST …/decisions`）：模型只回答固定格式的问题，给出概率。
    Decision,
}

impl DirectorApiKind {
    /// `decision`（不分大小写）为决策模型，其余一律按对话模型。
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("decision") {
            DirectorApiKind::Decision
        } else {
            DirectorApiKind::Chat
        }
    }

    /// 写回 `env.conf` 的码。
    pub fn as_str(self) -> &'static str {
        match self {
            DirectorApiKind::Chat => "chat",
            DirectorApiKind::Decision => "decision",
        }
    }
}

/// 决策模型的倍数门槛默认值（所有者 2026-12-13 认可 1.5）。
pub const DEFAULT_DIRECTOR_DECIDE_RATIO: f64 = 1.5;
/// 点名门槛默认值。
pub const DEFAULT_DIRECTOR_NAMED_THRESHOLD: f64 = 0.7;
/// 新角色门槛默认值。
pub const DEFAULT_DIRECTOR_NEW_CHAR_THRESHOLD: f64 = 0.85;
/// 新角色冷却默认值（用户回合）。
pub const DEFAULT_DIRECTOR_NEW_CHAR_COOLDOWN: u32 = 10;

/// Environment variable overriding [`Settings::director_api_kind`].
///
/// `decision` = 决策模型接口（Decider / Jev 一类：固定输出、不写文字、不调工具）；
/// 缺键或其他值 = `chat`，即原来的对话模型接口。两种接口共用导演的端点、模型与密钥。
pub const ENV_DIRECTOR_API_KIND: &str = "DIORAMA_DIRECTOR_API_KIND";

/// Environment variable overriding [`Settings::director_decide_ratio`].
///
/// 决策模型选下一位发言者时，第一名的概率至少是第二名的这么多倍才直接采纳；
/// 否则在「概率不低于第一名 / 倍数」的几个人里挑本会话发言最少的。默认 1.5。
pub const ENV_DIRECTOR_DECIDE_RATIO: &str = "DIORAMA_DIRECTOR_DECIDE_RATIO";

/// Environment variable overriding [`Settings::director_named_threshold`].
///
/// 决策模型判断「玩家这句点名了某角色」的概率门槛，默认 0.7。
pub const ENV_DIRECTOR_NAMED_THRESHOLD: &str = "DIORAMA_DIRECTOR_NAMED_THRESHOLD";

/// Environment variable overriding [`Settings::director_new_char_threshold`].
///
/// 决策模型判断「需要新角色登场」的概率门槛，默认 0.85（非必要不新建）。
pub const ENV_DIRECTOR_NEW_CHAR_THRESHOLD: &str = "DIORAMA_DIRECTOR_NEW_CHAR_THRESHOLD";

/// Environment variable overriding [`Settings::director_new_char_cooldown`].
///
/// 决策模型提过新角色（或提案被拒）之后，隔多少个用户回合才再问一次，默认 10。
pub const ENV_DIRECTOR_NEW_CHAR_COOLDOWN: &str = "DIORAMA_DIRECTOR_NEW_CHAR_COOLDOWN";

/// Environment variable overriding [`Settings::director_economy_mode`].
///
/// `true` enables the economy mode: within one user turn, only the first
/// speaker decision consults the director LLM; later speakers in the same
/// turn are picked by the local round-robin picker. `false` — the default —
/// asks the director LLM for every decision, because a later character may
/// still need to be *specified* (owner's call, 2026-12-09).
pub const ENV_DIRECTOR_ECONOMY_MODE: &str = "DIORAMA_DIRECTOR_ECONOMY_MODE";

/// Environment variable overriding [`Settings::as_triggers_reply`].
///
/// `true`：`/as` 代演一句之后立刻让角色们接话（同 `/continue`）。缺省 / 其他值
/// = 不接，代演只是写下一句台词（作者 2026-12-17：两种用法都有，做成选项）。
pub const ENV_AS_TRIGGERS_REPLY: &str = "DIORAMA_AS_TRIGGERS_REPLY";

/// Environment variable overriding [`Settings::note_slot_enabled`].
///
/// 缺省 / 其他值 = 开：角色每条回复末尾带「【记】」一栏（`note_slot`），把这一轮
/// 要带走的事、看法与心情的变化记下来。`false` = 关，角色只在主动调用写入工具时
/// 才记（真实模型上几乎不会发生，见 `note_slot` 模块注释）。
pub const ENV_NOTE_SLOT: &str = "DIORAMA_NOTE_SLOT";

/// Environment variable overriding [`Settings::retract_on_delete`].
///
/// 缺省 / 其他值 = 开：删除发言时撤回它带来的状态变化（契约 §5.3）。`false` =
/// 只删发言，派生数据一律不动。
pub const ENV_RETRACT_ON_DELETE: &str = "DIORAMA_RETRACT_ON_DELETE";

/// Environment variable overriding [`Settings::retract_positions`].
///
/// 缺省 / 其他值 = 开：撤回时位置也一并撤回。`false` = 位置字段不参与撤回。
/// 只在 [`ENV_RETRACT_ON_DELETE`] 开着时起作用。
pub const ENV_RETRACT_POSITIONS: &str = "DIORAMA_RETRACT_POSITIONS";

/// Environment variable overriding [`Settings::divergence_threshold`].
///
/// The name the Tauri settings page writes into `env.conf`, so the value a user
/// types in the app is the same value the next `diorama chat` process reads.
pub const ENV_DIVERGENCE_THRESHOLD: &str = "DIORAMA_DIVERGENCE_THRESHOLD";

/// Environment variable overriding [`Settings::self_write_rounds`].
///
/// Present for the same reason [`ENV_DIVERGENCE_THRESHOLD`] is: the
/// backstop's threshold is a tuning knob, and a knob that can only be changed
/// by editing source is not a knob. A user who wants the old every-five-rounds
/// cadence back — or a test that needs to reach the threshold without typing
/// fifty exchanges — can set it.
pub const ENV_SELF_WRITE_ROUNDS: &str = "DIORAMA_SELF_WRITE_ROUNDS";

/// Environment variable overriding [`Settings::role_anchor_unlock_turn`].
///
/// The first user turn on which a character is offered the tool that writes
/// its own role anchors. Same reason as the other two knobs: it is a tuning
/// value, and a tuning value that can only be changed by editing source is not
/// one. Zero means "offer it from the first turn", which is what a test that
/// wants the tool without typing fifty exchanges sets.
pub const ENV_ROLE_ANCHOR_UNLOCK_TURN: &str = "DIORAMA_ROLE_ANCHOR_UNLOCK_TURN";

/// Environment variable overriding [`Settings::semantic_recall_threshold`].
///
/// The admission threshold for semantic recall. It is a tuning knob, so a
/// value that can only be changed by editing source is not a knob. Stored in
/// `env.conf` by the settings page and read back by the next chat process.
pub const ENV_SEMANTIC_RECALL_THRESHOLD: &str = "DIORAMA_SEMANTIC_RECALL_THRESHOLD";

/// Measured default for [`Settings::semantic_recall_threshold`].
///
/// `dio_retrieval`'s five-genre RP probe (`tests/rp_threshold_probe.rs`) puts
/// the lowest correct match at 0.543 and the highest wrong match at 0.453 on
/// raw bge cosine. 0.5 is the widest zero-false-recall point between them.
pub const DEFAULT_SEMANTIC_RECALL_THRESHOLD: f32 = 0.5;

/// The shipped default for [`Settings::role_anchor_unlock_turn`].
///
/// Fifty user turns. Below that, a role has not had time to become anything
/// the author did not write on the card, and a value the model supplies that
/// early is one it then defends for the rest of the session.
pub const DEFAULT_ROLE_ANCHOR_UNLOCK_TURN: u32 = 50;

/// Environment variable overriding [`Settings::history_window`].
///
/// The name the Tauri settings page writes into `env.conf`, so the window a
/// user types in the app is the window the next `diorama chat` process reads.
/// `--window` still wins on the command line: an override for one process is
/// what a flag is for, and a stored value that silently beat it would make the
/// flag a lie.
pub const ENV_HISTORY_WINDOW: &str = "DIORAMA_HISTORY_WINDOW";

/// Environment variable overriding [`Settings::history_records_per_turn`].
///
/// The multiplier behind the message ceiling — `history_window × this` records.
/// Separate from the window because the two answer different questions (how many
/// of my own lines do I remember, versus how much text am I willing to pay for)
/// and a single value cannot hold both once the cast changes size.
pub const ENV_HISTORY_RECORDS_PER_TURN: &str = "DIORAMA_HISTORY_RECORDS_PER_TURN";

/// The shipped default for [`Settings::history_window`].
///
/// Twenty of the character's own utterances, capped at twenty user rounds and
/// two hundred records. See [`dio_core::window`] for why all three exist.
pub const DEFAULT_HISTORY_WINDOW: usize = 20;

/// The shipped default for [`Settings::history_records_per_turn`].
///
/// Ten records per window turn, so the shipped window of twenty is a message
/// ceiling of two hundred — owner's number (2026-11-17).
pub const DEFAULT_HISTORY_RECORDS_PER_TURN: usize = 10;

/// Environment variable overriding [`Settings::director_endpoint`].
///
/// The name the Tauri settings page writes into `env.conf`, so the gateway a
/// user picks in the app is the one the next `diorama chat` process dials.
/// Unlike the write and chat roles there is no default behind it: unset means
/// the director role is never registered, and multi-character mode keeps the
/// round-robin fallback that existed before the decision layer did.
pub const ENV_DIRECTOR_ENDPOINT: &str = "DIORAMA_DIRECTOR_ENDPOINT";

/// Environment variable overriding [`Settings::director_model`].
///
/// [`Settings::build_hub`] registers the director only when this **and**
/// [`ENV_DIRECTOR_ENDPOINT`] are both set, which is why a blank here is worth
/// naming: the symptom is a director that silently does not exist, with no
/// error and no fallback note anywhere.
pub const ENV_DIRECTOR_MODEL: &str = "DIORAMA_DIRECTOR_MODEL";

/// Environment variable overriding [`Settings::director_timeout`], in whole
/// seconds.
///
/// A budget on how long a turn may wait for a scheduling decision, not on a
/// reply: the director runs one round ahead of the text it feeds, so this is
/// the knob for "the director is costing me visible time". An unparseable or
/// zero value falls back to the endpoint default, because a mistyped optional
/// knob must not stop a session.
pub const ENV_DIRECTOR_TIMEOUT_SECS: &str = "DIORAMA_DIRECTOR_TIMEOUT_SECS";

/// Environment variable overriding [`Settings::director_max_retries`].
///
/// How many times the director asks before giving up and letting the rules
/// layer schedule the turn. Tunable from the environment rather than fixed in
/// source because both halves of the trade — what a retry costs the provider
/// bill, and what it costs the user in visible waiting — belong to whoever is
/// running the story, and the fallback is lossless, so a low number is a
/// legitimate choice rather than a mistake.
pub const ENV_DIRECTOR_MAX_RETRIES: &str = "DIORAMA_DIRECTOR_MAX_RETRIES";

/// Environment variable overriding [`Settings::director_retry_base_delay`], in
/// milliseconds.
///
/// Milliseconds rather than seconds because the useful range is in the
/// hundreds: the retry exists to cover a provider that blinked, and a full
/// second spent waiting before a lossless fallback is a turn the user watches
/// sit empty. The base doubles (capped at 8s) with ±25% jitter.
pub const ENV_DIRECTOR_RETRY_DELAY_MS: &str = "DIORAMA_DIRECTOR_RETRY_DELAY_MS";

/// Environment variable overriding [`Settings::state_endpoint`].
///
/// The name the Tauri settings page writes into `env.conf`. The state role is
/// the world-evolution layer — health, position, card mutations, scene events —
/// and, like the director, unset means unregistered: state changes then come
/// only from explicit `/heal` and `/move` commands.
pub const ENV_STATE_ENDPOINT: &str = "DIORAMA_STATE_ENDPOINT";

/// Environment variable overriding [`Settings::state_model`].
///
/// Registered only together with [`ENV_STATE_ENDPOINT`], for the reason
/// [`ENV_DIRECTOR_MODEL`] gives: a half-configured role is a feature that
/// quietly is not there.
pub const ENV_STATE_MODEL: &str = "DIORAMA_STATE_MODEL";

/// Environment variable overriding [`Settings::state_timeout`], in whole
/// seconds.
///
/// Its own knob rather than a reuse of [`ENV_DIRECTOR_TIMEOUT_SECS`] for the
/// reason the two roles are separate settings at all: they are usually
/// different models on different gateways, and one shared timeout is the wrong
/// length for at least one of them.
pub const ENV_STATE_TIMEOUT_SECS: &str = "DIORAMA_STATE_TIMEOUT_SECS";

/// Environment variable overriding [`Settings::state_max_retries`].
///
/// The retry budget before the state role gives up and leaves the change to
/// the explicit `/heal` and `/move` commands. The operator sets it for the same
/// reason they set [`ENV_DIRECTOR_MAX_RETRIES`]: a retry costs the bill and
/// costs the wait, and giving up is lossless.
pub const ENV_STATE_MAX_RETRIES: &str = "DIORAMA_STATE_MAX_RETRIES";

/// How many user rounds with no state change may pass before StateLLM runs.
///
/// StateLLM used to run after *every* round. It is now a quiet-world backstop:
/// as long as someone is changing state (a character about itself, the user,
/// or an approved proposal about someone else) the objective fact layer is
/// already being maintained and a model call is unnecessary. Five is the
/// owner's number; it is a deliberate design constant, not a settings knob —
/// a knob that can only be justified by "maybe someone wants it different"
/// is exactly what the design review forbids.
pub const STATE_LLM_QUIET_ROUNDS: u32 = 5;

/// Environment variable overriding [`Settings::state_retry_base_delay`], in
/// milliseconds.
///
/// Milliseconds for the same reason [`ENV_DIRECTOR_RETRY_DELAY_MS`] is, and it
/// doubles on the same schedule.
pub const ENV_STATE_RETRY_DELAY_MS: &str = "DIORAMA_STATE_RETRY_DELAY_MS";

/// Environment variable overriding [`Settings::card_endpoint`].
///
/// The card-generation role: it writes *new* character cards and never edits
/// one, so it is a role of its own rather than a second use of `write`. Unset
/// means unregistered, and a manual "generate character" request then fails
/// with "no card role configured" rather than silently borrowing the chat
/// model — a card is an authoring artifact, and the model that authors it
/// should be a choice the operator made.
pub const ENV_CARD_ENDPOINT: &str = "DIORAMA_CARD_ENDPOINT";

/// Environment variable overriding [`Settings::card_model`].
///
/// Registered only together with [`ENV_CARD_ENDPOINT`], for the reason
/// [`ENV_DIRECTOR_MODEL`] gives: a half-configured role is a feature that
/// quietly is not there.
pub const ENV_CARD_MODEL: &str = "DIORAMA_CARD_MODEL";

/// Environment variable overriding [`Settings::card_timeout`], in whole
/// seconds.
///
/// Generous relative to the chat timeout by design: a card is not read in a
/// turn, so the user is not watching a bubble wait, and a truncated card is
/// worse than a slow one — the fields the model did not finish are the fields
/// the character will be missing for the rest of the story.
pub const ENV_CARD_TIMEOUT_SECS: &str = "DIORAMA_CARD_TIMEOUT_SECS";

/// Environment variable overriding [`Settings::portrait_endpoint`].
///
/// The base URL of the 立绘 lane — the image service the portrait step talks
/// to, of the protocol [`ENV_PORTRAIT_KIND`] names. Unset means
/// [`dio_core::portrait::PortraitError::Unset`]: no image is generated and
/// the card text is unaffected, because design §7 makes a failed image
/// non-fatal rather than a failed card.
pub const ENV_PORTRAIT_ENDPOINT: &str = "DIORAMA_PORTRAIT_ENDPOINT";

/// Environment variable overriding [`Settings::portrait_workflow`].
///
/// Path to a ComfyUI workflow JSON file. `None` selects the provider's
/// built-in minimal txt2img graph, which is the right default for a first run
/// and the reason the knob is a path rather than a blob of JSON in
/// `env.conf` — a workflow is something a user edits in an editor and saves,
/// not something they type into a settings box.
pub const ENV_PORTRAIT_WORKFLOW: &str = "DIORAMA_PORTRAIT_WORKFLOW";

/// Environment variable overriding [`Settings::portrait_kind`]:
/// `openai` / `comfyui` / `sdwebui`.
///
/// Absent means `comfyui`, not the endpoint registry's `openai` default:
/// before the 立绘 lane existed, [`ENV_PORTRAIT_ENDPOINT`] could only be a
/// ComfyUI server, and an `env.conf` written then has the URL and no kind. An
/// unrecognised word also falls back to `comfyui` — the same "the knob you
/// mistyped does not stop the program" policy as every other value here.
pub const ENV_PORTRAIT_KIND: &str = "DIORAMA_PORTRAIT_KIND";

/// Environment variable overriding [`Settings::portrait_model`].
///
/// What the model means depends on the kind: the `model` field of an OpenAI
/// images request, the checkpoint a ComfyUI workflow loads through
/// `{{ckpt_name}}`, the `sd_model_checkpoint` an SD WebUI switches to. Unset is
/// legitimate for the latter two (the workflow names its own / the loaded one).
pub const ENV_PORTRAIT_MODEL: &str = "DIORAMA_PORTRAIT_MODEL";

/// Environment variable overriding [`Settings::portrait_timeout`], in whole
/// seconds. Bounds one portrait — for ComfyUI the whole submit-and-poll, for
/// the other two the single request.
pub const ENV_PORTRAIT_TIMEOUT_SECS: &str = "DIORAMA_PORTRAIT_TIMEOUT_SECS";

/// Environment variable overriding [`Settings::tts_endpoint`].
///
/// 语音一路的接口地址（OpenAI 兼容，到 `/v1` 为止）。没设就是这一路没接：
/// 台词不显示朗读按钮，别的都不受影响。
pub const ENV_TTS_ENDPOINT: &str = "DIORAMA_TTS_ENDPOINT";

/// Environment variable overriding [`Settings::tts_model`]. 可以不填：
/// Aurivox 这类服务按 `voice` 选声音，不需要模型名。
pub const ENV_TTS_MODEL: &str = "DIORAMA_TTS_MODEL";

/// Environment variable overriding [`Settings::tts_timeout`], in whole seconds.
/// 管一段话的合成。零样本引擎冷启动可能要一两分钟，默认放得宽。
pub const ENV_TTS_TIMEOUT_SECS: &str = "DIORAMA_TTS_TIMEOUT_SECS";

/// Environment variable overriding [`Settings::tts_format`]：`response_format`，
/// 缺省 `wav`（各家都出、不用转码；mp3 在有的服务上要另装 ffmpeg）。
pub const ENV_TTS_FORMAT: &str = "DIORAMA_TTS_FORMAT";

/// Environment variable overriding [`Settings::tts_autoplay`]：`true` 时新定稿的
/// 角色台词自动朗读。缺省不读。
pub const ENV_TTS_AUTOPLAY: &str = "DIORAMA_TTS_AUTOPLAY";

/// Reply strategy for multi-character conversations.
///
/// Controls how the system picks which character responds next in a
/// multi-character scene. The setting travels from the Tauri settings
/// page through `env.conf` and is read here by [`Settings::from_env`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReplyStrategy {
    /// Natural order: director LLM decides, fallback to round-robin.
    #[default]
    Natural,
    /// List order: strict round-robin by character list order.
    List,
    /// Auto: pick the character with the fewest replies.
    Auto,
}

impl ReplyStrategy {
    /// Parse a strategy from a string (case-insensitive).
    ///
    /// Returns `None` for unrecognised values so the caller can fall back
    /// to [`ReplyStrategy::default`].
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "natural" => Some(Self::Natural),
            "list" => Some(Self::List),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// Environment variable overriding [`Settings::hard_cap`], in whole responses.
///
/// The name the Tauri settings page writes into `env.conf`, so the ceiling a
/// user sets in the app is the ceiling the next `diorama chat` process obeys.
/// A knob worth overriding because it is a taste judgement about pacing: how
/// many lines a character may hold the floor before the user gets it back is
/// not the same number in a scene-driven story and in a banter one.
pub const ENV_HARD_CAP: &str = "DIORAMA_HARD_CAP";

/// Environment variable overriding [`Settings::decay_factor`].
///
/// Present for the same reason [`ENV_HARD_CAP`] is, and it travels through the
/// same `env.conf` block. A factor, so the override is a decimal — `0.5` makes
/// the characters hand the floor back sooner than the shipped `0.7`.
///
/// It is a `Settings` field rather than a variable the director reads itself
/// because the geometric rule rolls a random number against it. A director that
/// consulted its surroundings made every multi-character test a coin flip that
/// only `set_var` could quiet — and `set_var` is process-global, so quieting one
/// test corrupted its neighbours.
pub const ENV_DECAY_FACTOR: &str = "DIORAMA_DECAY_FACTOR";

/// Environment variable overriding [`Settings::reply_strategy`].
///
/// The name the Tauri settings page writes into `env.conf`, so the value
/// a user picks in the app is the same value the next `diorama chat`
/// process reads. Accepts `natural`, `list`, or `auto` (case-insensitive).
pub const ENV_REPLY_STRATEGY: &str = "DIORAMA_REPLY_STRATEGY";

/// Environment variable overriding [`Settings::world_name`].
///
/// The name the Tauri settings page writes into `env.conf`, so the world
/// name a user types in the app is the one a headless `diorama chat` reports.
/// An unset or blank value is "no world name" — the top bar then has nothing
/// to show, which is the honest state for a session nobody has named.
pub const ENV_WORLD_NAME: &str = "DIORAMA_WORLD_NAME";

/// Environment variable overriding [`Settings::unresolved_name`].
///
/// The word a **person** is shown for somebody nobody can name — a character
/// whose card was deleted, an id in a body that never resolved. The Tauri
/// settings page writes it into `env.conf`, so the word the owner picks in the
/// app is the word the next process prints.
///
/// It is **not** the model's word for the same situation: a model reads
/// `{{char_00000099:未具名}}` and is told that identity has no name, while a
/// person reads 「查无此人」. Two audiences, two words — a model copies what it
/// is shown, so a noun phrase in a prompt becomes a name in a memory.
///
/// An unset or blank value means "the default", not "no word": a blank would
/// put nothing where a person should be.
pub const ENV_UNRESOLVED_NAME: &str = "DIORAMA_UNRESOLVED_NAME";

/// 一轮里没有任何角色回应时，写给玩家的那一行系统提示。
///
/// **空串是有效值**：它关掉这条提示。这与本文件里其它字符串旋钮的
/// 「空 = 未设置」不同 —— 一个池子空了却没人开口的回合，玩家有权选择
/// 不被一句系统话安慰。
pub const ENV_NO_REPLY_NOTICE: &str = "DIORAMA_NO_REPLY_NOTICE";

/// [`Settings::no_reply_notice`] 的默认值。
///
/// 一句话，不是协议标记：它走 `@note` 通道，前端把它渲染成一行独立的小字。
///
/// 文案受 `frontend/src/copyRules.ts` 的语域约束（陈述句、无人称、无语气词），
/// 测试 `the_default_no_reply_notice_is_product_prose` 钉住这份约束在 Rust 侧
/// 的回潮。
pub const DEFAULT_NO_REPLY_NOTICE: &str = "此刻没有可回应的角色。";

/// Resolved configuration for the roles this layer can reach.
///
/// A plain value with no I/O in it, so every layer above can be tested by
/// constructing one.
///
/// The two roles are configured separately all the way down rather than sharing
/// one endpoint. Splitting them is the first thing anybody does -- a small local
/// model judging candidate memories while a larger one does the talking -- and a
/// shared field would have to be split later by every caller at once.
///
/// `PartialEq` and not `Eq`: [`Settings::decay_factor`] is an `f64`, and
/// pretending otherwise would be a `bool` that lies. Nothing keys a map or
/// deduplicates on a `Settings`; the equality that exists is for tests that
/// compare a resolved configuration against an expected one.
/// 历史图片的边界按什么算。
///
/// 两种都实现、都露在设置里、默认用户轮 —— 选择权归用户，不替他挑一个「更优」的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageReplayMode {
    /// 用户回合：与角色说不说话无关，群聊里沉默的角色不会放大范围。
    UserRounds,
    /// 角色回合：这个角色自己最近 N 次开口之间。沉默久了范围会变宽，这是定义。
    CharacterRounds,
}

impl ImageReplayMode {
    /// 稳定标识，写进 `env.conf`。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserRounds => "user",
            Self::CharacterRounds => "character",
        }
    }

    /// 从配置值读；不认识的一律按默认（用户轮）。
    #[must_use]
    pub fn from_config(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "character" => Self::CharacterRounds,
            _ => Self::UserRounds,
        }
    }
}

/// One text lane's optional sampling overrides. `None` never reaches the wire.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LaneSampling {
    /// `temperature`；`None` 不发送。
    pub temperature: Option<f32>,
    /// `top_p`；`None` 不发送。
    pub top_p: Option<f32>,
    /// 单次回复的 token 上限；`None` 不发送。
    pub max_tokens: Option<u32>,
}

impl LaneSampling {
    /// Read one lane's three `DIORAMA_*` keys with the shared rules.
    fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>, prefix: &str) -> Self {
        let key = |suffix: &str| lookup(&format!("{prefix}_{suffix}"));
        Self {
            temperature: parse_temperature(key("TEMPERATURE")),
            top_p: parse_top_p(key("TOP_P")),
            max_tokens: parse_max_tokens(key("MAX_TOKENS")),
        }
    }

    /// As the model-request options the hub applies.
    #[cfg(feature = "llm-http")]
    pub fn request_options(&self) -> dio_llm::backend::http_chat::ChatRequestOptions {
        dio_llm::backend::http_chat::ChatRequestOptions {
            temperature: self.temperature,
            top_p: self.top_p,
            max_tokens: self.max_tokens,
            streaming: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
/// 引擎一次运行要用的全部配置。由 `env.conf`、环境变量或宿主（ABI 的启动请求）填好后交给引擎，引擎自己不再去读别处。
pub struct Settings {
    /// OpenAI-compatible base URL for the write role.
    pub write_endpoint: String,
    /// Model name for the write role, as the provider spells it.
    pub write_model: String,
    /// Per-request timeout for the write role, or `None` for the endpoint's.
    pub write_timeout: Option<Duration>,
    /// OpenAI-compatible base URL for the conversation role.
    pub chat_endpoint: String,
    /// Model name for the conversation role, as the provider spells it.
    pub chat_model: String,
    /// Per-request timeout for the conversation role, or `None` for the
    /// endpoint's.
    ///
    /// Unlike [`Settings::write_timeout`] this is `Some` by default -- see
    /// [`DEFAULT_CHAT_TIMEOUT`] for why the generic endpoint default is the
    /// wrong length for a reply somebody is waiting on.
    pub chat_timeout: Option<Duration>,
    /// How long a failed background job waits before the next attempt, and
    /// the ceiling that doubling stops at.
    ///
    /// `None` means the queue's own default — 500 ms doubling to five minutes.
    /// Those are the right numbers for a real session: a provider that is rate
    /// limiting wants to be left alone, and hammering it is how a temporary
    /// limit becomes a ban.
    ///
    /// It is here because a test cannot wait out five minutes, not because
    /// production has any business changing it. A test that needs the retry path
    /// sets this to milliseconds and still exercises the same scheduling code —
    /// the backoff calculation, the deadline, the kick on a new submit — so what
    /// is shortened is the wall clock and not the behaviour under test.
    ///
    /// Nothing in the CLI sets it. If a value were ever read from the
    /// environment, a user could set a zero backoff and turn the anti-hammer
    /// protection off, which is exactly the failure the default exists to
    /// prevent.
    /// How long one round waits for its state settlement before deferring.
    ///
    /// Five minutes in production: state changes are applied in narrative order,
    /// so a round that returns before its settlement lets a later one overtake
    /// it. Shortening this does not skip that state — the job stays ordered
    /// behind the head and lands on a later round. It only moves the wait, which
    /// is what makes it safe for a test to shorten: a provider that is failing
    /// means every round otherwise waits out the full budget, and a test driving
    /// two of them would spend ten minutes proving a fact that takes a
    /// millisecond to check.
    pub state_settle_wait: Duration,
    /// The first retry delay for a failed background job; `None` keeps the
    /// queue's own 500 ms.
    pub queue_retry_base_delay: Option<Duration>,
    /// The ceiling the doubling above stops at; `None` keeps five minutes.
    pub queue_retry_max_backoff: Option<Duration>,
    /// Whether the conversation model is allowed to produce a reasoning trace.
    ///
    /// `false` by default, which asks the provider to skip it.
    ///
    /// This is a *request* setting and never a post-processing one. A reply is
    /// stored exactly as it was generated -- `ChatReply` is explicit that
    /// quietly cleaning up model output makes the transcript disagree with what
    /// the model actually said -- so the only honest moment to decline paying
    /// for a hidden reasoning trace is before it is produced.
    pub chat_thinking: bool,
    /// 对话回复是否使用真实 SSE 流式输出；导演、状态、记忆不受影响。
    pub chat_streaming: bool,
    /// 对话通道采样参数；`None` = 不发送。
    pub chat_temperature: Option<f32>,
    /// 对话通道 top_p；`None` = 不发送。
    pub chat_top_p: Option<f32>,
    /// 对话通道 token 上限；`None` = 不发送。
    pub chat_max_tokens: Option<u32>,
    /// Per-lane sampling overrides for the non-chat text lanes.
    pub write_sampling: LaneSampling,
    /// 导演通道采样参数。
    pub director_sampling: LaneSampling,
    /// 状态通道采样参数。
    pub state_sampling: LaneSampling,
    /// 造卡通道采样参数。
    pub card_sampling: LaneSampling,
    /// Whether the card lane may think. Off by default, like `chat_thinking`.
    pub card_thinking: bool,
    /// 「重写这条回复」一次给几条候选。
    ///
    /// owner 的口径：条数放在设置里，因为它是**按次收费**的开关 —— 一次要五条
    /// 就是一次请求五句，而不是五次请求。`0` 与 [`Self::reply_autogen`] 为
    /// `false` 表示同一件事的两种说法（打开面板先不花钱），两者都会被尊重。
    pub reply_candidates: usize,
    /// 打开「重写这条回复」面板时是否立刻生成候选。
    ///
    /// 默认 `true`：点开就想看到几个选择。关掉之后面板只有一个「生成」按钮 ——
    /// 给那些只想改一两个字、不想为此付一次模型调用的人。
    pub reply_autogen: bool,
    /// 历史图片按哪种轮次重发。默认用户轮。
    pub image_replay_mode: ImageReplayMode,
    /// 保留多少轮以内的图；`0` 表示只发当前轮。**不设上限**：上限就是上下文窗口。
    pub image_replay_rounds: usize,
    /// Whether the chat LLM is offered `request_card_generation`.
    ///
    /// `true` by default. When `false` the tool is absent from both the text
    /// tools section and the native `tools` list — never advertised in one and
    /// withheld from the other.
    pub card_tool_enabled: bool,
    /// 「状态」一路是否启用。`false` 时即使配了端点与模型也不建状态模型。
    pub state_enabled: bool,
    /// 「导演」一路是否启用。`false` 时即使配了端点与模型也不建导演模型。
    pub director_enabled: bool,
    /// Optional endpoint for the director LLM role. When `Some`, the director
    /// role is registered in the hub and the director LLM decision layer is
    /// available in multi-character mode.
    pub director_endpoint: Option<String>,
    /// Director 省话模式：`true` 时每个用户回合内只有第一次选人问 director
    /// LLM，本回合后续选人由本地 round-robin 决定 —— 一轮最多省 7 次调用。
    /// 默认 `false`（每次选人都问 LLM）：所有者 2026-12-09 裁决 —— 第一轮
    /// 说完话后，后续角色仍可能需要被导演指定，此模式只做成可选。
    pub director_economy_mode: bool,
    /// `/as` 代演之后是否立刻触发下一轮角色回复。默认 `false`。
    pub as_triggers_reply: bool,
    /// 角色回复末尾的「【记】」一栏。See [`ENV_NOTE_SLOT`].
    pub note_slot_enabled: bool,
    /// 删除发言时撤回它带来的变化。See [`ENV_RETRACT_ON_DELETE`].
    pub retract_on_delete: bool,
    /// 撤回时位置也一并撤回。See [`ENV_RETRACT_POSITIONS`].
    pub retract_positions: bool,
    /// Model name for the director role, as the provider spells it.
    pub director_model: Option<String>,
    /// 导演走哪种接口：对话模型（默认）还是决策模型。
    pub director_api_kind: DirectorApiKind,
    /// 决策模型：第一名对第二名的概率倍数门槛。
    pub director_decide_ratio: f64,
    /// 决策模型：点名判定的概率门槛。
    pub director_named_threshold: f64,
    /// 决策模型：新角色判定的概率门槛。
    pub director_new_char_threshold: f64,
    /// 决策模型：两次新角色判定之间至少隔几个用户回合。
    pub director_new_char_cooldown: u32,
    /// Per-request timeout for the director role.
    pub director_timeout: Option<Duration>,
    /// Maximum retry attempts for the director LLM before falling back to
    /// rule-based round-robin.
    ///
    /// Exponential backoff with jitter is applied between attempts, capped at
    /// 25 seconds. The schedule matches `dio_llm::hub::backoff_delay`
    /// (1s / 5s / 25s at the default base delay).
    pub director_max_retries: u32,
    /// Base delay for the first retry. Each subsequent retry quintuples this
    /// value (capped at 25s, with jitter that only shortens).
    pub director_retry_base_delay: Duration,
    /// Optional endpoint for the state LLM role. When `Some`, the state
    /// role is registered in the hub and the state LLM decision layer is
    /// available in multi-character mode.
    pub state_endpoint: Option<String>,
    /// Model name for the state role, as the provider spells it.
    pub state_model: Option<String>,
    /// Per-request timeout for the state role.
    pub state_timeout: Option<Duration>,
    /// Maximum retry attempts for the state LLM before falling back to
    /// rule-based round-robin.
    pub state_max_retries: u32,
    /// Base retry delay for state-lane jobs. Handed to the background queue
    /// as the state lane's backoff base; growth and ceiling follow the queue's
    /// own retry semantics (`dio_bg_queue` ×2 backoff, jobs never dropped),
    /// not the 5× chat schedule — state work is not pacing a user's turn.
    pub state_retry_base_delay: Duration,
    /// Optional endpoint for the card-generation role. When `Some` together
    /// with [`Self::card_model`], [`Self::build_hub`] registers
    /// [`Role::card`](dio_llm::Role::card) and both card-generation entry
    /// points (manual and LLM tool) become usable.
    ///
    /// A role of its own rather than a second use of `write`: the write role
    /// authors *prose*, and a card is a structured artifact whose schema the
    /// caller validates. Sharing a role would make the choice of model for one
    /// silently apply to the other.
    pub card_endpoint: Option<String>,
    /// Model name for the card role, as the provider spells it.
    pub card_model: Option<String>,
    /// Per-request timeout for the card role.
    pub card_timeout: Option<Duration>,
    /// Base URL of the 立绘 lane's image service, e.g.
    /// `http://127.0.0.1:8188`. `None` means no portrait step: a proposal is
    /// staged with its text and no `raw.png`, and approval writes a card with
    /// no portrait assets.
    pub portrait_endpoint: Option<String>,
    /// Path to a ComfyUI workflow JSON to submit for each portrait. `None`
    /// selects the provider's built-in minimal txt2img graph. ComfyUI only;
    /// ignored by the other two kinds.
    pub portrait_workflow: Option<PathBuf>,
    /// Which protocol [`Self::portrait_endpoint`] speaks. See
    /// [`ENV_PORTRAIT_KIND`] for why the absent value is ComfyUI.
    pub portrait_kind: crate::endpoints::EndpointKind,
    /// The 立绘 lane's model / checkpoint. See [`ENV_PORTRAIT_MODEL`].
    pub portrait_model: Option<String>,
    /// Budget for one portrait. `None` = the provider's default.
    pub portrait_timeout: Option<Duration>,
    /// 语音一路的接口地址。See [`ENV_TTS_ENDPOINT`].
    pub tts_endpoint: Option<String>,
    /// 语音一路的模型名。See [`ENV_TTS_MODEL`].
    pub tts_model: Option<String>,
    /// 一段话的合成时限。`None` = [`crate::tts_lane`] 的默认值。
    pub tts_timeout: Option<Duration>,
    /// `response_format`。See [`ENV_TTS_FORMAT`].
    pub tts_format: String,
    /// 新台词自动朗读。See [`ENV_TTS_AUTOPLAY`].
    pub tts_autoplay: bool,
    /// debt-2 phase 10: how many consecutive divergent observations a
    /// character's field must accumulate before a long-term evaluation is due.
    ///
    /// A `Settings` field rather than a constant read at the call site, because
    /// the phase-6 contract says the threshold is a parameter and the phase-10
    /// acceptance criterion is that *changing it in the app changes what the
    /// runtime does* — which is only true if the value travels from the settings
    /// file into the watcher. Zero is rejected at parse time rather than clamped
    /// here: a zero threshold is not a threshold, it is a busy loop.
    ///
    /// Defaults to [`dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD`].
    pub divergence_threshold: u32,
    /// M2: how many user rounds a character may go without writing any of
    /// its own memories before the write-LLM backstop is scheduled for it.
    ///
    /// A `Settings` field for the reason the divergence threshold is one: the
    /// backstop is a fallback, and how long a fallback waits is a judgement the
    /// person running the story should make. Zero is rejected in
    /// [`SelfWriteCounter::with_threshold`](crate::self_write_counter::SelfWriteCounter::with_threshold)
    /// rather than clamped — a zero threshold is not a backstop, it is the main
    /// path this was moved out of the way for.
    ///
    /// Defaults to the context window ([`DEFAULT_HISTORY_WINDOW`], or the
    /// configured `history_window` when only that is set): a stretch of talk
    /// is written down before it slides out of the window.
    pub self_write_rounds: u32,
    /// The first user turn on which a character is offered
    /// `set_own_role_anchors`.
    ///
    /// The role a character has moved into is the slowest thing about it to
    /// become, so it is the one field the model is not asked to supply early.
    /// Before this turn the tool is absent from the tool list entirely rather
    /// than rejecting a call: a model that cannot see a tool does not ask for
    /// it, and nothing has to explain a field it was not yet meant to hold.
    ///
    /// Zero means "offer it from the first turn" and is *not* rejected: unlike a
    /// threshold, zero here is a coherent reading (no wait at all), and a test
    /// that wants the tool without typing fifty exchanges needs it.
    ///
    /// Defaults to [`DEFAULT_ROLE_ANCHOR_UNLOCK_TURN`].
    pub role_anchor_unlock_turn: u32,
    /// How many of a character's own utterances its context window keeps.
    ///
    /// The window is the **tightest** of three boundaries — this many of the
    /// character's own lines, the same number of user rounds, and a ceiling in
    /// records derived from [`Self::history_records_per_turn`] — and this is the
    /// number the other two are derived from.
    ///
    /// Zero is legal and means "no history at all": it is the control arm for
    /// measuring what the history actually buys, which is why it is not filtered
    /// out the way a zero threshold is.
    ///
    /// Defaults to [`DEFAULT_HISTORY_WINDOW`].
    pub history_window: usize,
    /// How many records one window turn may carry — the message ceiling, as a
    /// multiplier.
    ///
    /// The first two boundaries count rounds, and a round is not a unit of cost:
    /// twenty rounds is forty records in a solo scene and three hundred and
    /// twenty with fifteen characters on stage. Both of those windows are
    /// "twenty rounds" and one of them is four times the prompt. This is the only
    /// one of the three that measures what is actually sent, which is why it is
    /// a separate number rather than a constant folded into the window.
    ///
    /// Defaults to [`DEFAULT_HISTORY_RECORDS_PER_TURN`] — ten, so the shipped
    /// window of twenty is a ceiling of two hundred records.
    pub history_records_per_turn: usize,
    /// How many consecutive character responses the director may allow before
    /// it *must* hand the conversation back to the user.
    ///
    /// A `Settings` field, and the director is *handed* the value rather than
    /// reading it, because both halves of that sentence are load-bearing: the
    /// ceiling is a choice the owner makes in the settings page, and a scheduler
    /// that went looking for its own configuration would be a conversation whose
    /// pacing depends on which door the process came in through — and a test
    /// whose outcome depends on the environment of the machine running it.
    ///
    /// Zero falls back to the default instead of being honoured: a ceiling of
    /// zero means no character may ever speak, which is a typo for "8" and not a
    /// pacing anyone would choose. (A single-character session is the way to
    /// actually ask for that.)
    ///
    /// Defaults to [`crate::multi_char::DEFAULT_HARD_CAP`].
    pub hard_cap: u32,
    /// The base of the geometric decay that decides whether *another* character
    /// answers before the user does.
    ///
    /// `0.7` per extra response already spoken this turn. Like
    /// [`Settings::hard_cap`] it arrives as data: the roll it feeds is random,
    /// so an ambient read here is the one knob that could turn a deterministic
    /// test into an intermittent one — which is what it was, and why the
    /// multi-character suite used to `set_var` it.
    ///
    /// Not range-checked. `1.0` means "never decay, stop only at the ceiling" —
    /// the value a test that must see the whole roster speak uses — and `0.0`
    /// means "exactly one response per user turn". Both are coherent readings,
    /// so a filter would only make the knob harder to turn.
    ///
    /// Defaults to [`crate::multi_char::DEFAULT_DECAY_FACTOR`].
    pub decay_factor: f64,
    /// Admission threshold for semantic recall on the bge model.
    ///
    /// A memory is recalled only when its score reaches this value. Raising it
    /// makes recall more conservative: a wrong recall is worse than no recall.
    /// The e5 model keeps its own measured threshold and is not affected.
    pub semantic_recall_threshold: f32,
    /// Reply strategy for multi-character mode: which character speaks next.
    ///
    /// `Natural` (default) lets the director LLM or round-robin decide;
    /// `List` follows strict character-list order; `Auto` picks whoever
    /// has spoken least.
    pub reply_strategy: ReplyStrategy,
    /// The name of the world this session happens in, as the top bar shows it.
    ///
    /// Empty by default, and empty means "show nothing" — which is why this
    /// field must never be given a placeholder value ("未命名世界"). A filler
    /// string would be persisted as if the user had chosen it, and the next
    /// launch would render it as a real title. An unnamed world is a world
    /// with no title-bar entry.
    ///
    /// Session metadata rather than Lorebook content: the Lorebook holds what
    /// is true inside the world, and a title is not a fact about it. It lives
    /// with the user-tunable settings because the user names their own world
    /// once, not per turn.
    pub world_name: String,
    /// The word shown to a **person** for somebody nobody can name.
    ///
    /// The owner's setting (see [`ENV_UNRESOLVED_NAME`]). It is not empty
    /// when read: an unset or blank setting falls back to
    /// [`crate::display::UNRESOLVED`], so a caller never has to decide what
    /// to print when there is no name to print.
    ///
    /// Separate from the model's word for the same situation
    /// (`dio_core::placeholder::UNNAMED_DISPLAY`): a model is told a *state*,
    /// a person is shown a *word for a person*.
    pub unresolved_name: String,
    /// 这一轮一个角色都没说话（因为候选池为空）时，写给玩家看的一行系统提示。
    ///
    /// 空串 = 不显示。它不是任何角色说的话，所以走 `@note` 通道；默认那句话
    /// 只描述事实，不假装是剧情的一部分。
    pub no_reply_notice: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            write_endpoint: DEFAULT_WRITE_ENDPOINT.to_owned(),
            write_model: DEFAULT_WRITE_MODEL.to_owned(),
            write_timeout: None,
            chat_endpoint: DEFAULT_CHAT_ENDPOINT.to_owned(),
            chat_model: DEFAULT_CHAT_MODEL.to_owned(),
            chat_timeout: Some(DEFAULT_CHAT_TIMEOUT),
            state_settle_wait: Duration::from_secs(300),
            queue_retry_base_delay: None,
            queue_retry_max_backoff: None,
            chat_thinking: false,
            chat_streaming: false,
            chat_temperature: None,
            chat_top_p: None,
            chat_max_tokens: None,
            write_sampling: LaneSampling::default(),
            director_sampling: LaneSampling::default(),
            state_sampling: LaneSampling::default(),
            card_sampling: LaneSampling::default(),
            card_thinking: false,
            reply_candidates: DEFAULT_REPLY_CANDIDATES,
            reply_autogen: true,
            image_replay_mode: ImageReplayMode::UserRounds,
            image_replay_rounds: DEFAULT_IMAGE_REPLAY_ROUNDS,
            card_tool_enabled: true,
            state_enabled: true,
            director_enabled: true,
            director_economy_mode: false,
            as_triggers_reply: false,
            note_slot_enabled: true,
            retract_on_delete: true,
            retract_positions: true,
            director_endpoint: None,
            director_model: None,
            director_api_kind: DirectorApiKind::Chat,
            director_decide_ratio: DEFAULT_DIRECTOR_DECIDE_RATIO,
            director_named_threshold: DEFAULT_DIRECTOR_NAMED_THRESHOLD,
            director_new_char_threshold: DEFAULT_DIRECTOR_NEW_CHAR_THRESHOLD,
            director_new_char_cooldown: DEFAULT_DIRECTOR_NEW_CHAR_COOLDOWN,
            director_timeout: None,
            director_max_retries: 3,
            director_retry_base_delay: Duration::from_secs(1),
            state_endpoint: None,
            state_model: None,
            state_timeout: None,
            state_max_retries: 3,
            state_retry_base_delay: Duration::from_secs(1),
            card_endpoint: None,
            card_model: None,
            card_timeout: None,
            portrait_endpoint: None,
            portrait_workflow: None,
            portrait_kind: crate::endpoints::EndpointKind::ComfyUi,
            portrait_model: None,
            portrait_timeout: None,
            tts_endpoint: None,
            tts_model: None,
            tts_timeout: None,
            tts_format: "wav".to_owned(),
            tts_autoplay: false,
            divergence_threshold: dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD,
            role_anchor_unlock_turn: DEFAULT_ROLE_ANCHOR_UNLOCK_TURN,
            history_window: DEFAULT_HISTORY_WINDOW,
            history_records_per_turn: DEFAULT_HISTORY_RECORDS_PER_TURN,
            // 默认与上下文窗口一致（2026-12-11 所有者裁决）。
            self_write_rounds: DEFAULT_HISTORY_WINDOW as u32,
            hard_cap: crate::multi_char::DEFAULT_HARD_CAP,
            decay_factor: crate::multi_char::DEFAULT_DECAY_FACTOR,
            semantic_recall_threshold: DEFAULT_SEMANTIC_RECALL_THRESHOLD,
            reply_strategy: ReplyStrategy::default(),
            world_name: String::new(),
            unresolved_name: crate::display::UNRESOLVED.to_owned(),
            no_reply_notice: DEFAULT_NO_REPLY_NOTICE.to_owned(),
        }
    }
}

impl Settings {
    /// The thinking policy the card lane's calls use.
    #[cfg(feature = "llm-http")]
    #[must_use]
    pub fn card_thinking_policy(&self) -> dio_llm::ThinkingPolicy {
        if self.card_thinking {
            dio_llm::ThinkingPolicy::ProviderDefault
        } else {
            dio_llm::ThinkingPolicy::Off
        }
    }

    #[cfg(feature = "llm-http")]
    /// 对话通道这一次请求的采样与流式设置。
    pub fn chat_request_options(&self) -> dio_llm::backend::http_chat::ChatRequestOptions {
        dio_llm::backend::http_chat::ChatRequestOptions {
            temperature: self.chat_temperature,
            top_p: self.chat_top_p,
            max_tokens: self.chat_max_tokens,
            streaming: self.chat_streaming,
        }
    }

    /// Apply the override rules to an injected name/value lookup, falling back
    /// to defaults.
    ///
    /// This is the function that knows the rules; [`Settings::from_env`] is the
    /// one wrapper that feeds them to the process environment. An in-process
    /// conversation is configured from `DIORAMA_*` pairs the host already
    /// composes — from `<config root>/env.conf` plus `keys.toml` — and
    /// `set_var`ing them into the real environment is not thread-safe and is
    /// explicitly not wanted for keys, so the pairs arrive through this lookup
    /// instead. The injectable closure is the same idiom as
    /// [`dio_core::paths::resolve_with`]: the rules live in one function that
    /// consults nothing ambient by itself.
    ///
    /// The parsing rules are byte-identical to the ones `from_env` has always
    /// applied — this is not a second, drifting copy of them. An unparseable or
    /// zero timeout is ignored rather than fatal: a typo in an optional tuning
    /// knob should not stop the program from running, and the value it would
    /// have replaced is a sane default anyway.
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let d = Settings::default();
        // A hit, set, non-empty, trimmed — the rule `from_env` applied to the
        // process environment (`FOO=` in a shell profile is how people disable
        // an override, and taking it literally would configure an endpoint of
        // `""`), now applied to whatever the lookup returns. A `""` from an
        // `env.conf` parse is the same "unset" as one from the environment, so
        // the rule belongs with the lookup, not with the environment.
        let var = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        Settings {
            write_endpoint: var(ENV_WRITE_ENDPOINT).unwrap_or(d.write_endpoint),
            write_model: var(ENV_WRITE_MODEL).unwrap_or(d.write_model),
            write_timeout: var(ENV_WRITE_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            chat_endpoint: var(ENV_CHAT_ENDPOINT).unwrap_or(d.chat_endpoint),
            chat_model: var(ENV_CHAT_MODEL).unwrap_or(d.chat_model),
            chat_timeout: var(ENV_CHAT_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs)
                // Not present on the write arm above, and not symmetry that
                // was missed. There, a rejected override falls through to
                // `None`, which *is* the default. Here the default is
                // `Some(DEFAULT_CHAT_TIMEOUT)`, so without this a typo in the
                // override would silently drop the conversation role back onto
                // the 20s endpoint default -- the exact value this crate went
                // out of its way not to use.
                .or(d.chat_timeout),
            // The queue backoff is `..d.queue_retry_*` and nothing else.
            // Every other field here is settable from the environment; this one
            // is not, and that is the point rather than an omission — a user who
            // could set a zero backoff would turn off the anti-hammer protection
            // that keeps a rate-limited provider from being hammered into a ban.
            // The cost of a real five-minute backoff is paid by tests, which set
            // the field directly.
            // Not overridable from the environment either, and for the same
            // reason as the queue backoff below: a shorter wait is a test
            // affordance, and a user who set it would be weakening the ordering
            // guarantee above rather than tuning anything.
            state_settle_wait: d.state_settle_wait,
            queue_retry_base_delay: d.queue_retry_base_delay,
            queue_retry_max_backoff: d.queue_retry_max_backoff,
            chat_thinking: var(ENV_CHAT_THINKING).is_some_and(|v| v.eq_ignore_ascii_case("on")),
            chat_streaming: var(ENV_CHAT_STREAMING).is_some_and(|v| v.eq_ignore_ascii_case("true")),
            chat_temperature: parse_temperature(var(ENV_CHAT_TEMPERATURE)),
            chat_top_p: parse_top_p(var(ENV_CHAT_TOP_P)),
            chat_max_tokens: parse_max_tokens(var(ENV_CHAT_MAX_TOKENS)),
            write_sampling: LaneSampling::from_lookup(&var, "DIORAMA_WRITE"),
            director_sampling: LaneSampling::from_lookup(&var, "DIORAMA_DIRECTOR"),
            state_sampling: LaneSampling::from_lookup(&var, "DIORAMA_STATE"),
            card_sampling: LaneSampling::from_lookup(&var, "DIORAMA_CARD"),
            card_thinking: var(ENV_CARD_THINKING).is_some_and(|v| v.eq_ignore_ascii_case("on")),
            // 越界收进 0..=6 而不是报错：这个数是用户手填的，6 以上一次请求就会
            // 长到模型开始交半句（见 `reply_rewrite::MAX_CANDIDATES`）。
            reply_candidates: var(ENV_REPLY_CANDIDATES)
                .and_then(|s| s.parse::<usize>().ok())
                .map_or(DEFAULT_REPLY_CANDIDATES, |n| {
                    n.min(crate::reply_rewrite::MAX_CANDIDATES)
                }),
            // 只有明确的 `false` 才关：缺键与写错都按「开」处理，与
            // `card_tool_enabled` 同一条理由 —— 一个打错的词不该悄悄关掉功能。
            reply_autogen: var(ENV_REPLY_AUTOGEN)
                .map_or(true, |v| !v.eq_ignore_ascii_case("false")),
            // 不设上限：更早的发言已经被窗口裁掉，再写一个上限等于把窗口大小
            // 抄一份到图片设置里，两份迟早对不上（owner 明确过）。
            image_replay_mode: var(ENV_IMAGE_REPLAY_MODE)
                .map_or(ImageReplayMode::UserRounds, |v| {
                    ImageReplayMode::from_config(&v)
                }),
            image_replay_rounds: var(ENV_IMAGE_REPLAY_ROUNDS)
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(DEFAULT_IMAGE_REPLAY_ROUNDS),
            // Default true: unset means the tool is offered. Only the exact
            // word `true` (any case) enables it; `false` — and anything else,
            // which is treated as a typo'd `false` — withholds it.
            card_tool_enabled: var(ENV_CARD_TOOL_ENABLED)
                .map_or(true, |v| v.eq_ignore_ascii_case("true")),
            // 缺键与写错都按「开」：一个打错的词不该悄悄关掉一整路模型。
            state_enabled: var(ENV_STATE_ENABLED)
                .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
            director_enabled: var(ENV_DIRECTOR_ENABLED)
                .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
            director_endpoint: var(ENV_DIRECTOR_ENDPOINT),
            director_economy_mode: var(ENV_DIRECTOR_ECONOMY_MODE)
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            as_triggers_reply: var(ENV_AS_TRIGGERS_REPLY)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true")),
            note_slot_enabled: var(ENV_NOTE_SLOT)
                .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
            retract_on_delete: var(ENV_RETRACT_ON_DELETE)
                .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
            retract_positions: var(ENV_RETRACT_POSITIONS)
                .map_or(true, |v| !v.trim().eq_ignore_ascii_case("false")),
            director_model: var(ENV_DIRECTOR_MODEL),
            director_api_kind: var(ENV_DIRECTOR_API_KIND)
                .map_or(DirectorApiKind::Chat, |v| DirectorApiKind::parse(&v)),
            //  四个决策旋钮：解析不了、非有限或越界都回到默认值 —— 一个写错的
            //  数字不该让导演永远选不出人或天天加人。
            director_decide_ratio: var(ENV_DIRECTOR_DECIDE_RATIO)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n >= 1.0)
                .unwrap_or(d.director_decide_ratio),
            director_named_threshold: var(ENV_DIRECTOR_NAMED_THRESHOLD)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
                .unwrap_or(d.director_named_threshold),
            director_new_char_threshold: var(ENV_DIRECTOR_NEW_CHAR_THRESHOLD)
                .and_then(|s| s.trim().parse::<f64>().ok())
                .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
                .unwrap_or(d.director_new_char_threshold),
            director_new_char_cooldown: var(ENV_DIRECTOR_NEW_CHAR_COOLDOWN)
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(d.director_new_char_cooldown),
            director_timeout: var(ENV_DIRECTOR_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            director_max_retries: var(ENV_DIRECTOR_MAX_RETRIES)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.director_max_retries),
            director_retry_base_delay: var(ENV_DIRECTOR_RETRY_DELAY_MS)
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_millis)
                .unwrap_or(d.director_retry_base_delay),
            state_endpoint: var(ENV_STATE_ENDPOINT),
            state_model: var(ENV_STATE_MODEL),
            state_timeout: var(ENV_STATE_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            state_max_retries: var(ENV_STATE_MAX_RETRIES)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.state_max_retries),
            state_retry_base_delay: var(ENV_STATE_RETRY_DELAY_MS)
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_millis)
                .unwrap_or(d.state_retry_base_delay),
            card_endpoint: var(ENV_CARD_ENDPOINT),
            card_model: var(ENV_CARD_MODEL),
            card_timeout: var(ENV_CARD_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            portrait_endpoint: var(ENV_PORTRAIT_ENDPOINT),
            portrait_workflow: var(ENV_PORTRAIT_WORKFLOW).map(PathBuf::from),
            portrait_kind: var(ENV_PORTRAIT_KIND)
                .and_then(|word| crate::endpoints::EndpointKind::parse(&word))
                .unwrap_or(d.portrait_kind),
            portrait_model: var(ENV_PORTRAIT_MODEL),
            portrait_timeout: var(ENV_PORTRAIT_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            tts_endpoint: var(ENV_TTS_ENDPOINT),
            tts_model: var(ENV_TTS_MODEL),
            tts_timeout: var(ENV_TTS_TIMEOUT_SECS)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|secs| *secs > 0)
                .map(Duration::from_secs),
            tts_format: var(ENV_TTS_FORMAT)
                .map(|f| f.trim().to_ascii_lowercase())
                .filter(|f| !f.is_empty())
                .unwrap_or(d.tts_format.clone()),
            tts_autoplay: var(ENV_TTS_AUTOPLAY)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true")),
            // Zero is ignored rather than clamped to 1. Clamping would make
            // a typo (`DIORAMA_DIVERGENCE_THRESHOLD=`) evaluate every character
            // every single round, which looks like a working feature and costs a
            // State LLM call per field per turn. Falling back to the default
            // makes the typo invisible instead — the honest failure for an
            // optional tuning knob, and the same policy as every timeout above.
            divergence_threshold: var(ENV_DIVERGENCE_THRESHOLD)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d.divergence_threshold),
            // Zero ignored rather than clamped, for the reason the divergence
            // threshold above gives: clamping would make a typo schedule an
            // extraction on every round, which is the cadence this setting
            // exists to move away from.
            // 没设（或设成 0）时跟着上下文窗口走：一段话滑出窗口之前，说过它的
            // 角色至少写过一次记忆。窗口也是 0（对照组）时退回内置默认。
            self_write_rounds: var(ENV_SELF_WRITE_ROUNDS)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .or_else(|| {
                    var(ENV_HISTORY_WINDOW)
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|n| *n > 0)
                })
                .unwrap_or(d.self_write_rounds),
            // No `filter(|n| *n > 0)` here, unlike the two thresholds above.
            // For those, zero is a busy loop. For this one, zero is the plain
            // meaning of "do not wait" — and it is the only way a test gets the
            // tool without typing fifty exchanges. Filtering it would make the
            // knob un-turnable-down, which is the opposite of what a knob is for.
            role_anchor_unlock_turn: var(ENV_ROLE_ANCHOR_UNLOCK_TURN)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(d.role_anchor_unlock_turn),
            // Zero is honoured, for the reason the field doc gives: a window of
            // zero is the control arm, not a broken session. A zero here is also
            // the only way to ask "what would it look like with no history",
            // which is a question worth being able to ask.
            history_window: var(ENV_HISTORY_WINDOW)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(d.history_window),
            // Zero falls back rather than being honoured. `records_per_turn: 0`
            // multiplies the window to nothing, so every prompt would arrive with
            // no history at all while the setting page still showed a window of
            // twenty — a mistyped box, not a request. `ConversationWindow` clamps
            // to one as well; the two guards are in different crates and neither
            // can see the other's caller.
            history_records_per_turn: var(ENV_HISTORY_RECORDS_PER_TURN)
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d.history_records_per_turn),
            // Zero falls back rather than being honoured: `hard_cap: 0` is "no
            // character may ever speak", which is what a mistyped box produces
            // and not what anyone means when they type it. The policy is the
            // divergence threshold's, not the role-anchor gate's — there zero is
            // a coherent "do not wait", here it is a broken session.
            hard_cap: var(ENV_HARD_CAP)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(d.hard_cap),
            // No range check, for the reason the field doc gives: `1.0` and
            // `0.0` are both things a caller may legitimately ask for, and a
            // `0.0` filtered out would silently restore the decay the owner just
            // turned off. Unparseable still means the default.
            decay_factor: var(ENV_DECAY_FACTOR)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(d.decay_factor),
            // No range check here either: an unusable or absent value falls
            // back to the measured default rather than turning recall off.
            semantic_recall_threshold: var(ENV_SEMANTIC_RECALL_THRESHOLD)
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|n| n.is_finite())
                .unwrap_or(d.semantic_recall_threshold),
            reply_strategy: var(ENV_REPLY_STRATEGY)
                .and_then(|s| ReplyStrategy::parse(&s))
                .unwrap_or(d.reply_strategy),
            // Trimmed, like every other string knob. An unset or whitespace
            // world name means "no world name", not a single space the top
            // bar would render as a title consisting of nothing.
            world_name: var(ENV_WORLD_NAME).unwrap_or_default(),
            // Trimmed like every other string knob, and falling back to the
            // default rather than to empty: a blank would leave a person
            // staring at nothing where a name should be.
            unresolved_name: var(ENV_UNRESOLVED_NAME)
                .unwrap_or_else(|| crate::display::UNRESOLVED.to_owned()),
            // 这里**不**走 `var` 的「空 = 未设置」规则：空串是关掉提示的
            // 有效方式，只有 lookup 完全没给值时才落到默认。`from_env` 的
            // `std::env::var` 对 `DIORAMA_NO_REPLY_NOTICE=` 返回 `Some("")`，
            // 所以带等号的空值确实能把它关掉。
            no_reply_notice: lookup(ENV_NO_REPLY_NOTICE)
                .map(|v| v.trim().to_owned())
                .unwrap_or_else(|| d.no_reply_notice.clone()),
        }
    }

    /// Read overrides from the process environment, falling back to defaults.
    ///
    /// The **only** function in this crate that reads the environment, and
    /// only in the sense that it hands `std::env::var`'s raw values to
    /// [`Settings::from_lookup`], which holds every rule. Nothing here decides
    /// anything a lookup could not decide; `from_lookup` in turn consults
    /// nothing ambient.
    pub fn from_env() -> Self {
        Self::from_lookup(&|name| std::env::var(name).ok())
    }

    /// Read overrides from every ambient source the product has.
    ///
    /// `<config root>/env.conf` — the file the settings page writes — first,
    /// then the process environment, then the shipped defaults. This is the
    /// entry point for anything a human runs: `diorama chat`, `diorama judge`,
    /// `diorama doctor` and the interface all call it, so the configuration a
    /// person sees in the settings page and the configuration the conversation
    /// resolves are the same value read the same way, not two parsers that can
    /// disagree.
    ///
    /// # Why the file beats the environment
    ///
    /// Deliberate, and it is the order every doc comment in this layer already
    /// claimed. A saved setting is an act of choice made in the product; a
    /// variable left in a shell profile by accident is not, and under
    /// environment-first it would silently win — the failure the settings page
    /// exists to prevent. The way to unset a value is to clear its box, not to
    /// hope nothing shadows it. `FOO=` in a shell profile still means "unset"
    /// through [`Settings::from_lookup`]'s own rule, and a blank line in
    /// `env.conf` is skipped by [`EnvConf::value`], so both routes reach the
    /// shipped default.
    pub fn from_files() -> Self {
        let conf = EnvConf::load();
        Self::from_lookup(&|name| conf.value(name))
    }

    /// The divergence configuration this app runs with.
    ///
    /// The one place [`Settings::divergence_threshold`] becomes a
    /// [`DivergenceConfig`]. Returning the config rather than the number is what
    /// keeps the phase-6 rule intact at the boundary: the watcher takes a
    /// validated config, so a threshold that `Settings` somehow held as zero
    /// cannot become a counter that fires every round — the call fails loudly
    /// instead.
    ///
    /// # Panics
    ///
    /// Never in practice. `from_env` and `Default` both refuse zero, and
    /// `DivergenceConfig::new` rejects only zero; a hand-built `Settings` with
    /// `divergence_threshold: 0` is the sole way in, and the message says so
    /// rather than silently substituting a threshold the caller did not choose.
    #[must_use]
    pub fn divergence_config(&self) -> DivergenceConfig {
        DivergenceConfig::new(self.divergence_threshold).unwrap_or_else(|e| {
            panic!("Settings::divergence_threshold is unusable ({e}); it must be a positive number")
        })
    }

    /// Build a hub with the `write` and `chat` roles registered.
    ///
    /// Concurrency and failure policy are left unset so the role defaults apply
    /// — this layer decides *where* to talk, not *how hard*. The defaults are
    /// not the same for the two roles, and must not be made the same: `write`
    /// degrades, `chat` surfaces. A chat failure that degraded would put
    /// invented text in a character's mouth.
    ///
    /// `chat` is registered **unconditionally**, including in a build that
    /// has no networked chat backend at all. `Hub::acquire` refuses a role it
    /// has never been told about, so an unregistered `chat` would make even the
    /// offline stub unreachable — metering is not optional, and a role that
    /// cannot take a lease cannot be metered. An endpoint that is never dialled
    /// costs nothing; a role that cannot be leased costs the whole command.
    ///
    /// Key lookup uses [`ChainKeyStore::standard`] (environment, then key
    /// file). Keys are **not required**: a local gateway legitimately needs
    /// none, and demanding one would make the default configuration fail.
    pub fn build_hub(&self) -> Result<Hub, HubError> {
        let mut write = Endpoint::new(self.write_endpoint.clone(), self.write_model.clone());
        if let Some(t) = self.write_timeout {
            write = write.with_timeout(t);
        }
        let mut chat = Endpoint::new(self.chat_endpoint.clone(), self.chat_model.clone());
        if let Some(t) = self.chat_timeout {
            chat = chat.with_timeout(t);
        }

        let mut hub = Hub::builder()
            .key_store(Box::new(ChainKeyStore::standard()))
            .register(Role::write(), write)
            .register(Role::chat(), chat);

        // Optional director role: only when the user explicitly configured it.
        // This is the "decision layer" for multi-character mode — without it,
        // the system falls back to round-robin + probabilistic decay.
        if let (Some(endpoint), Some(model)) = (&self.director_endpoint, &self.director_model) {
            let mut director_ep = Endpoint::new(endpoint.clone(), model.clone());
            if let Some(t) = self.director_timeout {
                director_ep = director_ep.with_timeout(t);
            }
            hub = hub.register(Role::director(), director_ep);
        }

        // Optional state role: only when the user explicitly configured it.
        // This is the "world evolution layer" — decides when character/world
        // state should change (health, position, card mutations, scene events).
        if let (Some(endpoint), Some(model)) = (&self.state_endpoint, &self.state_model) {
            let mut state_ep = Endpoint::new(endpoint.clone(), model.clone());
            if let Some(t) = self.state_timeout {
                state_ep = state_ep.with_timeout(t);
            }
            hub = hub.register(Role::state(), state_ep);
        }

        // Optional card-generation role: only when the user configured both
        // halves. Unset means neither card-generation entry point is available,
        // and the caller is told so rather than being handed the chat role —
        // see [`ENV_CARD_ENDPOINT`].
        if let (Some(endpoint), Some(model)) = (&self.card_endpoint, &self.card_model) {
            let mut card_ep = Endpoint::new(endpoint.clone(), model.clone());
            if let Some(t) = self.card_timeout {
                card_ep = card_ep.with_timeout(t);
            }
            hub = hub.register(Role::card(), card_ep);
        }

        hub.build()
    }
}

/// `<config root>/env.conf`, read as data — the file the settings page writes.
///
/// # Why the reader lives below the writer
///
/// The interface owns the *writing*: which boxes map to which names, how a
/// masked key is resolved, what a form saves. This owns the *reading*, and that
/// split is the point. With the reader inside the Tauri crate, every other
/// entry point had to guess at it — the CLI and `doctor` read only the process
/// environment, and the four knobs read with `std::env::var` inside this crate
/// did the same — so one file had several parsers, each free to know a
/// different subset of its names. A setting saved in the interface then reached
/// the conversation or it did not, depending on who asked, with nothing
/// reporting which.
///
/// # Why there is no list of names
///
/// The old reader walked a hand-written list of the names it would look for.
/// Every list drifts from the knobs on both sides of it, and it drifts quietly:
/// a name added to `Settings` or to the settings page is simply absent until
/// somebody notices that the value they saved does nothing. This reads pairs
/// and answers whatever is asked, so the only list is the set of names the
/// settings page writes and the set of names the runtime consults — which are
/// kept equal by the test below, not by a third copy in between.
pub struct EnvConf {
    /// Where the file was read from, or `None` when the config root itself
    /// could not be resolved — which is a different failure from an empty file,
    /// and says so in [`EnvConf::read_error`].
    location: Option<PathBuf>,
    /// Why nothing was read, when the reason is not "there is no file".
    read_error: Option<String>,
    entries: Vec<(String, String)>,
}

impl EnvConf {
    /// The file's name inside the config root.
    pub const FILE: &'static str = dio_core::paths::DEFAULT_ENV_FILE;

    /// Where the file lives: the config root plus [`EnvConf::FILE`].
    ///
    /// One function because the half that writes it and the half that reads it
    /// must agree on the path — `keys.toml` has the same rule for the same
    /// reason. The root comes from `dio_core::paths`, so `DIORAMA_HOME` and
    /// `XDG_CONFIG_HOME` mean here what they mean everywhere else.
    ///
    /// # Errors
    ///
    /// Whatever `dio_core::paths::config_dir` reports.
    pub fn path() -> Result<PathBuf, dio_core::paths::PathError> {
        dio_core::paths::config_dir().map(|dir| dir.join(Self::FILE))
    }

    /// Read the file and take a snapshot of it.
    ///
    /// Never fails. A missing file is the ordinary state of a fresh install and
    /// of a portable run that has not opened the settings page yet, and the
    /// shipped defaults plus the process environment are a legitimate answer —
    /// so an empty snapshot is the right result, not an error the user has to
    /// dismiss before chatting. A file that exists but cannot be read is
    /// reported through [`EnvConf::read_error`] and printed by `doctor`,
    /// because that one is worth a line: it means the settings the user saved
    /// are being ignored for a reason they cannot see in the interface.
    #[must_use]
    pub fn load() -> Self {
        let Ok(path) = Self::path() else {
            return Self {
                location: None,
                read_error: Some("the config root could not be resolved".to_owned()),
                entries: Vec::new(),
            };
        };
        match std::fs::read_to_string(&path) {
            Ok(content) => Self {
                location: Some(path),
                read_error: None,
                entries: Self::parse(&content),
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self {
                location: Some(path),
                read_error: None,
                entries: Vec::new(),
            },
            Err(err) => Self {
                location: Some(path),
                read_error: Some(err.to_string()),
                entries: Vec::new(),
            },
        }
    }

    /// Parse the file's `export NAME="value"` lines into pairs, in file order.
    ///
    /// Deliberately narrow, and deliberately not a failure: a line without the
    /// `export ` prefix or without an `=` is skipped, because a hand-added
    /// comment in a file read at the start of every conversation must not stop
    /// the program. The values come back exactly as written, blank included —
    /// "blank means unset" is [`EnvConf::value`]'s decision and
    /// [`Settings::from_lookup`]'s rule, not something the parse hides.
    #[must_use]
    pub fn parse(content: &str) -> Vec<(String, String)> {
        let mut result = Vec::new();
        for line in content.lines() {
            let Some(line) = line.trim().strip_prefix("export ") else {
                continue;
            };
            let Some(eq_pos) = line.find('=') else {
                continue;
            };
            let key = line[..eq_pos].trim().to_string();
            let value = line[eq_pos + 1..]
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            if !key.is_empty() {
                result.push((key, value));
            }
        }
        result
    }

    /// Merge a set of new values into an existing env.conf, keeping everything
    /// the settings page does not know about.
    ///
    /// The old writer rebuilt the whole file from the form's fields. Anything
    /// without a field — a hand-added key, a comment, a blank line — was
    /// erased on the next save, even though the runtime still reads it. This
    /// touches only the names handed in `updates`:
    ///
    /// - a name with `Some(value)` is replaced where it first appears, and any
    ///   later duplicate is dropped; if it was absent, it is appended;
    /// - a name with `None` is removed, which is how an emptied input clears a
    ///   key (the old writer did the same by simply not emitting it);
    /// - every other line is copied verbatim, in file order.
    #[must_use]
    pub fn merge(existing: &str, updates: &[(String, Option<String>)]) -> String {
        let mut result: Vec<String> = Vec::new();
        let mut seen: Vec<String> = Vec::new();

        for line in existing.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("export ") {
                if let Some(eq) = rest.find('=') {
                    let key = rest[..eq].trim();
                    if let Some((_, value)) = updates.iter().find(|(k, _)| k == key) {
                        if !seen.iter().any(|k| k == key) {
                            seen.push(key.to_string());
                            if let Some(v) = value {
                                result.push(format!("export {}=\"{}\"", key, v));
                            }
                        }
                        continue;
                    }
                }
            }
            result.push(line.to_string());
        }

        for (key, value) in updates {
            if seen.iter().any(|k| k == key) {
                continue;
            }
            if let Some(v) = value {
                result.push(format!("export {}=\"{}\"", key, v));
            }
        }

        let mut out = result.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// A snapshot from pairs already in hand — for a test that must not touch
    /// this machine's config root, and for the settings page's own display of
    /// what is on disk.
    #[must_use]
    pub fn from_entries(entries: Vec<(String, String)>) -> Self {
        Self {
            location: None,
            read_error: None,
            entries,
        }
    }

    /// Everything the file says, as written, in file order.
    ///
    /// The settings page reads the form's fields off this list. It must not see
    /// the process environment, and it must not see the defaults: a box showing
    /// a value the file does not contain is a box that tells the user they have
    /// a setting they do not.
    #[must_use]
    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// The file this snapshot came from, when the path resolved.
    #[must_use]
    pub fn location(&self) -> Option<&Path> {
        self.location.as_deref()
    }

    /// Why the snapshot is empty and that is not the ordinary "no file".
    #[must_use]
    pub fn read_error(&self) -> Option<&str> {
        self.read_error.as_deref()
    }

    /// The value one name resolves to: this file first, then the process
    /// environment.
    ///
    /// A blank or whitespace-only line in the file is skipped rather than
    /// offered as the answer, so clearing a box in the settings page falls
    /// through to whatever else is configured and finally to the shipped
    /// default — the same "set but empty is unset" rule
    /// [`Settings::from_lookup`] applies to whatever it is handed.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<String> {
        self.file_value(name).or_else(|| std::env::var(name).ok())
    }

    /// What the file itself says for one name, with a blank read as "not said".
    ///
    /// Split from [`EnvConf::value`] so the rule is testable without the
    /// process-wide environment — the same reason [`Settings::from_lookup`]
    /// takes a lookup instead of reading the environment itself.
    #[must_use]
    fn file_value(&self, name: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }
}

/// Resolve one name through the sources [`Settings::from_files`] uses.
///
/// For the last two knobs that live outside `Settings`: the tool budget
/// (`crate::tool_call::ENV_MAX_TOOL_ITERATIONS` and
/// `crate::tool_call::ENV_MAX_TOOL_CALLS`). They stay outside because the code
/// that spends them is `dio_app::tool_call::parse_tool_calls`, a pure function
/// reached from the director, the state role and the chat loop alike — none of
/// which carries a `Settings` down there. Threading one through is a refactor of
/// its own, and this is the seam that keeps the ambient read out of `dio_llm`
/// meanwhile.
///
/// Each of those reads `std::env::var` directly, which was correct while the
/// conversation ran as a child process whose environment the interface filled
/// from `env.conf`, and became quietly wrong when the conversation moved into
/// this process: the file was still written, the boxes still showed the saved
/// numbers, and the runtime saw the defaults. They go through here instead so
/// there is one order to have opinions about.
///
/// The pacing knobs went the other way —
/// [`Settings::hard_cap`] and [`Settings::decay_factor`] — because the thing
/// that consumes them, `MultiCharDirector`, is built exactly once, in a function
/// already holding a `Settings`. A value that can arrive as data should not be
/// read from the surroundings: the decay rolls a random number, so its ambient
/// version made the multi-character suite's determinism depend on the machine.
#[must_use]
pub fn env_conf_value(name: &str) -> Option<String> {
    EnvConf::load().value(name)
}

/// The first user turn on which a character is offered
/// `set_own_role_anchors`, read the same way [`Settings`] resolves every other
/// knob: the settings file first, then the environment, then the shipped
/// default.
///
/// Lives here rather than being passed into the tool list so that the gate has
/// exactly one definition. Two callers each resolving it would be two places
/// to forget, and the failure would be a gate that opens or stays shut
/// depending on who asked.
#[must_use]
pub fn role_anchor_unlock_turn() -> u32 {
    Settings::from_files().role_anchor_unlock_turn
}

#[cfg(test)]
mod tests {
    use super::*;

    /// debt-2 phase 10: the number the settings page writes must be the
    /// number the watcher runs with. A setting that is displayed but not read is
    /// the exact failure this test exists to prevent — the user changes 50 to 5
    /// and nothing happens, with no error anywhere.
    #[test]
    fn the_configured_divergence_threshold_reaches_the_watcher_config() {
        let s = Settings {
            divergence_threshold: 5,
            ..Default::default()
        };
        assert_eq!(s.divergence_config().threshold(), 5);
    }

    /// The shipped default is the named constant, not a literal restated here.
    #[test]
    fn the_default_divergence_threshold_is_the_documented_one() {
        let s = Settings::default();
        assert_eq!(
            s.divergence_threshold,
            dio_core::divergence::DEFAULT_DIVERGENCE_THRESHOLD
        );
        assert_eq!(s.divergence_config().threshold(), s.divergence_threshold);
    }

    /// The window and its multiplier ship as the two numbers the window module
    /// documents: twenty turns, ten records per turn — two hundred records.
    ///
    /// Pinned against `dio_core` rather than against a literal, because the
    /// constant that says "ten" is the one the window's own tests are written
    /// against. A default restated in two crates is a default that disagrees in
    /// one of them the day somebody tunes the other.
    #[test]
    fn the_window_defaults_to_twenty_turns_and_two_hundred_records() {
        let s = Settings::default();
        assert_eq!(s.history_window, DEFAULT_HISTORY_WINDOW);
        assert_eq!(s.history_window, 20);
        assert_eq!(
            s.history_records_per_turn,
            dio_core::window::RECORDS_PER_WINDOW_TURN
        );
        assert_eq!(
            s.history_window * s.history_records_per_turn,
            200,
            "the shipped pair is owner's two hundred messages"
        );
    }

    /// A multiplier of zero falls back instead of blanking every prompt.
    ///
    /// Unlike the window itself — where zero is a real choice — zero here
    /// multiplies the window to nothing while the settings page still shows a
    /// window of twenty. That is a mistyped box, so it reads as the default.
    #[test]
    fn a_zero_multiplier_is_a_typo_rather_than_a_demand_for_no_history() {
        let s = Settings::from_lookup(&|name| match name {
            ENV_HISTORY_RECORDS_PER_TURN => Some("0".to_owned()),
            _ => None,
        });
        assert_eq!(
            s.history_records_per_turn, DEFAULT_HISTORY_RECORDS_PER_TURN,
            "zero is the one value this knob cannot mean what it says"
        );

        let zero_window = Settings::from_lookup(&|name| match name {
            ENV_HISTORY_WINDOW => Some("0".to_owned()),
            _ => None,
        });
        assert_eq!(
            zero_window.history_window, 0,
            "but a zero window is the control arm and is honoured"
        );
    }

    /// M2: the shipped default is the named constant, for the same reason
    /// the divergence default above is — a literal restated in two places is a
    /// number that changes in one of them.
    #[test]
    fn the_default_self_write_rounds_is_the_documented_one() {
        assert_eq!(
            Settings::default().self_write_rounds as usize,
            DEFAULT_HISTORY_WINDOW
        );
    }

    /// A configured threshold reaches the counter the chat loop builds. A
    /// setting that is displayed but not read is a setting that changes nothing
    /// with no error anywhere, which is the exact failure this guards — and it
    /// is the failure that would otherwise be invisible here, because the
    /// `extraction_wire` suite is the only thing that reads this value and it
    /// sets it rather than inheriting it.
    #[test]
    fn a_configured_self_write_rounds_reaches_the_counter() {
        let s = Settings {
            self_write_rounds: 5,
            ..Default::default()
        };
        let counter = crate::self_write_counter::SelfWriteCounter::with_threshold(
            s.self_write_rounds as usize,
        );
        assert_eq!(counter.threshold(), 5);
    }

    /// Zero is ignored rather than clamped, for the same reason the
    /// divergence threshold above is: `SelfWriteCounter::with_threshold` panics
    /// on zero, and a panic on a mistyped env var would take down a chat session
    /// that a clamped value would have run.
    #[test]
    fn a_zero_self_write_rounds_falls_back_to_the_default() {
        std::env::set_var(ENV_SELF_WRITE_ROUNDS, "0");
        let s = Settings::from_env();
        std::env::remove_var(ENV_SELF_WRITE_ROUNDS);
        assert_eq!(s.self_write_rounds, Settings::default().self_write_rounds);
    }

    #[test]
    fn defaults_point_at_a_local_endpoint() {
        let s = Settings::default();
        assert!(
            s.write_endpoint.starts_with("http://127.0.0.1"),
            "the default must not send anybody's text off the machine: {}",
            s.write_endpoint
        );
        assert_eq!(s.write_model, DEFAULT_WRITE_MODEL);
        assert_eq!(s.write_timeout, None);
    }

    #[test]
    fn a_hub_builds_offline_from_defaults() {
        // `build_hub` must not need a socket: it is called before anybody has
        // decided whether to make a request.
        let hub = Settings::default().build_hub().expect("offline build");
        let ep = hub.resolve(&Role::write()).expect("write is registered");
        assert_eq!(ep.base_url(), DEFAULT_WRITE_ENDPOINT);
        assert_eq!(ep.model(), DEFAULT_WRITE_MODEL);
    }

    #[test]
    fn the_role_default_concurrency_survives_registration() {
        // This layer must not silently widen the write threshold.
        let hub = Settings::default().build_hub().unwrap();
        let ep = hub.resolve(&Role::write()).unwrap();
        assert_eq!(ep.max_concurrency(), Role::write().default_concurrency());
    }

    #[test]
    fn the_conversation_role_is_registered_even_with_no_backend_to_reach() {
        // The default build has no networked chat backend, and `chat` is
        // registered anyway: `Hub::acquire` refuses an unknown role, so leaving
        // it out would make the offline stub unreachable through the hub, which
        // is the only path to it.
        let hub = Settings::default().build_hub().expect("offline build");
        let ep = hub.resolve(&Role::chat()).expect("chat is registered");
        assert_eq!(ep.base_url(), DEFAULT_CHAT_ENDPOINT);
        assert_eq!(ep.model(), DEFAULT_CHAT_MODEL);
    }

    #[test]
    fn the_conversation_role_gets_a_longer_timeout_than_the_write_role() {
        // The generic endpoint default is sized for a background write. A person
        // waiting on a local model that is still loading its weights is the case
        // it would break, so this layer must override it -- and must keep
        // overriding it.
        let hub = Settings::default().build_hub().expect("offline build");
        let chat = hub.resolve(&Role::chat()).expect("chat is registered");
        let write = hub.resolve(&Role::write()).expect("write is registered");
        assert_eq!(chat.timeout(), DEFAULT_CHAT_TIMEOUT);
        assert!(
            chat.timeout() > write.timeout(),
            "a reply is waited on, a write is not: chat={:?} write={:?}",
            chat.timeout(),
            write.timeout()
        );
    }

    #[test]
    fn an_explicit_none_still_defers_to_the_endpoint() {
        // The override is a default, not a floor. Setting the field to `None`
        // must still hand the decision back to the endpoint, or the escape
        // hatch quietly stops existing.
        //
        // Named for what it actually asserts. The neighbouring behaviour --
        // `from_lookup` treating an unparseable DIORAMA_CHAT_TIMEOUT_SECS as
        // absent and landing on 120s rather than 20s -- is NOT covered here,
        // because exercising it through `from_env` means mutating
        // process-global environment state while the rest of this suite runs
        // in parallel. It is held by the `.or(d.chat_timeout)` line in
        // `from_lookup` and, now that the lookup is injectable, by
        // `an_unusable_timeout_in_the_lookup_falls_back_to_the_default`.
        let s = Settings {
            chat_timeout: None,
            ..Settings::default()
        };
        let hub = s.build_hub().unwrap();
        assert_ne!(
            hub.resolve(&Role::chat()).unwrap().timeout(),
            DEFAULT_CHAT_TIMEOUT,
            "an explicit None must not be overridden back to the chat default"
        );
    }

    #[test]
    fn thinking_is_off_unless_it_is_asked_for() {
        assert!(
            !Settings::default().chat_thinking,
            "a hidden reasoning trace must not be the default cost of a line of dialogue"
        );
    }

    /// The card tool is offered unless the owner turns it off.
    #[test]
    fn the_card_tool_is_on_by_default() {
        assert!(
            Settings::default().card_tool_enabled,
            "a character asking for somebody new is the feature working"
        );
    }

    /// `true`/`false` are read case-insensitively; unset is the default (on).
    #[test]
    fn the_card_tool_switch_reads_true_and_false_from_the_lookup() {
        let on = Settings::from_lookup(&|name| {
            (name == ENV_CARD_TOOL_ENABLED).then(|| "TRUE".to_owned())
        });
        assert!(on.card_tool_enabled);

        let off = Settings::from_lookup(&|name| {
            (name == ENV_CARD_TOOL_ENABLED).then(|| "false".to_owned())
        });
        assert!(!off.card_tool_enabled);

        let unset = Settings::from_lookup(&|_| None);
        assert_eq!(
            unset.card_tool_enabled,
            Settings::default().card_tool_enabled
        );
    }

    #[test]
    fn the_portrait_lane_reads_kind_model_and_timeout() {
        use crate::endpoints::EndpointKind;
        let pairs = [
            (ENV_PORTRAIT_ENDPOINT, "http://127.0.0.1:7860"),
            (ENV_PORTRAIT_KIND, "SDWebUI"),
            (ENV_PORTRAIT_MODEL, "anything-v5"),
            (ENV_PORTRAIT_TIMEOUT_SECS, "240"),
        ];
        let s = Settings::from_lookup(&|name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| (*v).to_owned())
        });
        assert_eq!(
            s.portrait_endpoint.as_deref(),
            Some("http://127.0.0.1:7860")
        );
        assert_eq!(s.portrait_kind, EndpointKind::SdWebUi);
        assert_eq!(s.portrait_model.as_deref(), Some("anything-v5"));
        assert_eq!(s.portrait_timeout, Some(Duration::from_secs(240)));
    }

    #[test]
    fn a_portrait_url_without_a_kind_is_the_comfyui_it_always_was() {
        use crate::endpoints::EndpointKind;
        let legacy = Settings::from_lookup(&|name| {
            (name == ENV_PORTRAIT_ENDPOINT).then(|| "http://127.0.0.1:8188".to_owned())
        });
        assert_eq!(legacy.portrait_kind, EndpointKind::ComfyUi);
        assert_eq!(legacy.portrait_model, None);
        assert_eq!(legacy.portrait_timeout, None);
        let typo =
            Settings::from_lookup(&|name| (name == ENV_PORTRAIT_KIND).then(|| "comfy".to_owned()));
        assert_eq!(typo.portrait_kind, EndpointKind::ComfyUi);
    }

    #[test]
    fn the_two_roles_keep_their_own_failure_policies() {
        // Registering both from one place must not make them one thing.
        assert_ne!(
            Role::write().default_failure_policy(),
            Role::chat().default_failure_policy()
        );
    }

    /// An unnamed world must read back as empty rather than as a placeholder.
    ///
    /// The top bar renders whatever it is given; a filler title persisted as
    /// if the user had typed it would be indistinguishable from a real one on
    /// the next launch.
    #[test]
    fn the_default_world_name_is_empty_not_a_placeholder() {
        assert!(
            Settings::default().world_name.is_empty(),
            "no world has been named yet, and a placeholder would be a lie"
        );
    }

    /// The word for somebody nobody can name must read back as **the default**,
    /// not as an empty string.
    ///
    /// An empty word would leave a person looking at nothing where a name
    /// should be — a rendering bug, not a statement about the world. So the
    /// default is what an unset setting means, and the setter never has to
    /// decide what to do about "nobody".
    #[test]
    fn an_unset_unresolved_name_reads_back_as_the_default() {
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        let s = Settings::from_env();
        assert_eq!(s.unresolved_name, crate::display::UNRESOLVED);
        assert!(!s.unresolved_name.trim().is_empty());
    }

    /// The owner's word must survive the round trip, exactly like every other
    /// env-backed setting.
    #[test]
    fn a_named_unresolved_name_survives_the_environment_round_trip() {
        std::env::set_var(ENV_UNRESOLVED_NAME, "查无此人");
        let s = Settings::from_env();
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        assert_eq!(s.unresolved_name, "查无此人");
    }

    /// A blank setting is "unset", not "an empty word".
    #[test]
    fn a_blank_unresolved_name_reads_back_as_the_default() {
        std::env::set_var(ENV_UNRESOLVED_NAME, "   ");
        let s = Settings::from_env();
        std::env::remove_var(ENV_UNRESOLVED_NAME);
        assert_eq!(
            s.unresolved_name,
            crate::display::UNRESOLVED,
            "空白不是「没有词」，是「没设」"
        );
    }

    /// The value typed in the app must be the value the next process reads —
    /// the same contract every other env-backed settings field holds.
    #[test]
    fn a_named_world_survives_the_environment_round_trip() {
        std::env::set_var(ENV_WORLD_NAME, "云隐剑冢");
        let s = Settings::from_env();
        std::env::remove_var(ENV_WORLD_NAME);
        assert_eq!(s.world_name, "云隐剑冢");
    }

    #[test]
    fn settings_are_carried_through_to_the_endpoint() {
        // `..default()` rather than naming every field: this test is about the
        // write role, and it should not have to be edited every time another
        // role is added -- an edit it cannot compile without, which is how a
        // test about one thing quietly becomes a test about all of them.
        let s = Settings {
            write_endpoint: "http://example.invalid/v1".to_owned(),
            write_model: "tiny".to_owned(),
            write_timeout: Some(Duration::from_secs(7)),
            ..Settings::default()
        };
        let hub = s.build_hub().unwrap();
        let ep = hub.resolve(&Role::write()).unwrap();
        assert_eq!(ep.base_url(), "http://example.invalid/v1");
        assert_eq!(ep.model(), "tiny");
        assert_eq!(ep.timeout(), Duration::from_secs(7));
    }

    /// The env **names** are the wire format, so they are pinned here the same
    /// way `dio_llm::hub::keys` pins `DIORAMA_KEY_CHAT`.
    ///
    /// Every one of these strings is what the Tauri settings page writes into
    /// `env.conf` and what a user's shell profile already carries, so renaming
    /// one does not break a build — it makes every existing setting quietly stop
    /// being read, with an error nowhere. The named-constant refactor this table
    /// came out of is exactly the moment such a rename becomes easy to type.
    ///
    /// The two at the bottom are not `Settings` fields — the tool budget is
    /// spent by code that never sees one — and they are in this table for that
    /// very reason: they were among the names the old per-name forwarding list
    /// dropped, and dropping one costs a saved setting without costing a compile.
    /// The reply ceiling beside them (`ENV_HARD_CAP`, `ENV_DECAY_FACTOR`) is now a
    /// `Settings` field for the opposite reason: a value that can travel as data
    /// should not be looked up ambiently.
    #[test]
    fn the_env_names_are_the_ones_the_settings_page_writes() {
        let pinned: &[(&str, &str)] = &[
            (ENV_WRITE_ENDPOINT, "DIORAMA_WRITE_ENDPOINT"),
            (ENV_WRITE_MODEL, "DIORAMA_WRITE_MODEL"),
            (ENV_WRITE_TIMEOUT_SECS, "DIORAMA_WRITE_TIMEOUT_SECS"),
            (ENV_CHAT_ENDPOINT, "DIORAMA_CHAT_ENDPOINT"),
            (ENV_CHAT_MODEL, "DIORAMA_CHAT_MODEL"),
            (ENV_CHAT_TIMEOUT_SECS, "DIORAMA_CHAT_TIMEOUT_SECS"),
            (ENV_CHAT_THINKING, "DIORAMA_CHAT_THINKING"),
            (ENV_CARD_THINKING, "DIORAMA_CARD_THINKING"),
            (ENV_CARD_TOOL_ENABLED, "DIORAMA_CARD_TOOL_ENABLED"),
            (ENV_STATE_ENABLED, "DIORAMA_STATE_ENABLED"),
            (ENV_DIRECTOR_ENABLED, "DIORAMA_DIRECTOR_ENABLED"),
            (ENV_DIRECTOR_ENDPOINT, "DIORAMA_DIRECTOR_ENDPOINT"),
            (ENV_DIRECTOR_ECONOMY_MODE, "DIORAMA_DIRECTOR_ECONOMY_MODE"),
            (ENV_DIRECTOR_MODEL, "DIORAMA_DIRECTOR_MODEL"),
            (ENV_DIRECTOR_TIMEOUT_SECS, "DIORAMA_DIRECTOR_TIMEOUT_SECS"),
            (ENV_DIRECTOR_MAX_RETRIES, "DIORAMA_DIRECTOR_MAX_RETRIES"),
            (
                ENV_DIRECTOR_RETRY_DELAY_MS,
                "DIORAMA_DIRECTOR_RETRY_DELAY_MS",
            ),
            (ENV_STATE_ENDPOINT, "DIORAMA_STATE_ENDPOINT"),
            (ENV_STATE_MODEL, "DIORAMA_STATE_MODEL"),
            (ENV_STATE_TIMEOUT_SECS, "DIORAMA_STATE_TIMEOUT_SECS"),
            (ENV_STATE_MAX_RETRIES, "DIORAMA_STATE_MAX_RETRIES"),
            (ENV_STATE_RETRY_DELAY_MS, "DIORAMA_STATE_RETRY_DELAY_MS"),
            (ENV_DIVERGENCE_THRESHOLD, "DIORAMA_DIVERGENCE_THRESHOLD"),
            (ENV_SELF_WRITE_ROUNDS, "DIORAMA_SELF_WRITE_ROUNDS"),
            (
                ENV_ROLE_ANCHOR_UNLOCK_TURN,
                "DIORAMA_ROLE_ANCHOR_UNLOCK_TURN",
            ),
            (ENV_HISTORY_WINDOW, "DIORAMA_HISTORY_WINDOW"),
            (
                ENV_HISTORY_RECORDS_PER_TURN,
                "DIORAMA_HISTORY_RECORDS_PER_TURN",
            ),
            (ENV_HARD_CAP, "DIORAMA_HARD_CAP"),
            (ENV_DECAY_FACTOR, "DIORAMA_DECAY_FACTOR"),
            (ENV_DIRECTOR_API_KIND, "DIORAMA_DIRECTOR_API_KIND"),
            (ENV_DIRECTOR_DECIDE_RATIO, "DIORAMA_DIRECTOR_DECIDE_RATIO"),
            (
                ENV_DIRECTOR_NAMED_THRESHOLD,
                "DIORAMA_DIRECTOR_NAMED_THRESHOLD",
            ),
            (
                ENV_DIRECTOR_NEW_CHAR_THRESHOLD,
                "DIORAMA_DIRECTOR_NEW_CHAR_THRESHOLD",
            ),
            (
                ENV_DIRECTOR_NEW_CHAR_COOLDOWN,
                "DIORAMA_DIRECTOR_NEW_CHAR_COOLDOWN",
            ),
            (
                ENV_SEMANTIC_RECALL_THRESHOLD,
                "DIORAMA_SEMANTIC_RECALL_THRESHOLD",
            ),
            (ENV_REPLY_STRATEGY, "DIORAMA_REPLY_STRATEGY"),
            (ENV_WORLD_NAME, "DIORAMA_WORLD_NAME"),
            (ENV_UNRESOLVED_NAME, "DIORAMA_UNRESOLVED_NAME"),
            (ENV_NO_REPLY_NOTICE, "DIORAMA_NO_REPLY_NOTICE"),
            (
                crate::tool_call::ENV_MAX_TOOL_ITERATIONS,
                "DIORAMA_MAX_TOOL_ITERATIONS",
            ),
            (
                crate::tool_call::ENV_MAX_TOOL_CALLS,
                "DIORAMA_MAX_TOOL_CALLS",
            ),
        ];
        for (named, on_the_wire) in pinned {
            assert_eq!(named, on_the_wire, "env name drifted: {named}");
        }
    }

    /// 默认那句话在场，而且空串确实能把它关掉 —— 后者是本项与其它字符串
    /// 旋钮唯一不同的规则，必须被钉住。
    #[test]
    fn the_no_reply_notice_defaults_to_a_sentence_and_empty_turns_it_off() {
        assert_eq!(Settings::default().no_reply_notice, DEFAULT_NO_REPLY_NOTICE);
        assert!(!DEFAULT_NO_REPLY_NOTICE.is_empty());

        let off = Settings::from_lookup(&|name| (name == ENV_NO_REPLY_NOTICE).then(String::new));
        assert_eq!(off.no_reply_notice, "", "空串是「不显示」，不是「用默认」");

        let custom = Settings::from_lookup(&|name| {
            (name == ENV_NO_REPLY_NOTICE).then(|| "  没人应声。  ".to_owned())
        });
        assert_eq!(custom.no_reply_notice, "没人应声。", "字符串旋钮照常 trim");
    }

    /// 默认那句话必须是产品说明文语域 —— 陈述句、无人称、无语气词、无含糊词。
    ///
    /// 词面取自 `frontend/src/copyRules.ts`（文案门禁的唯一规则表）在本串上
    /// 会命中的那几条；那份规则表扫不到 Rust 常量，所以在这里钉一份等价断言。
    /// 旧默认值「啊咧，好像没有得到任何回应。」正是语气词加含糊词，这条测试
    /// 让它不能再回来。
    #[test]
    fn the_default_no_reply_notice_is_product_prose() {
        let text = DEFAULT_NO_REPLY_NOTICE;

        let colloquial = ["吗", "呢", "吧", "嘛", "啊", "呀", "哦", "啦", "啥", "咋"];
        let hedging = ["好像", "大概", "似乎", "或许", "也许", "应该是"];
        let person = ["您", "你", "我们", "我的"];

        for word in colloquial {
            assert!(!text.contains(word), "默认文案含语气词「{word}」：{text}");
        }
        for word in hedging {
            assert!(!text.contains(word), "默认文案含含糊词「{word}」：{text}");
        }
        for word in person {
            assert!(!text.contains(word), "默认文案含第二人称「{word}」：{text}");
        }
        assert!(text.ends_with('。'), "默认文案是陈述句，以句号收束：{text}");
    }

    /// The host's composed pairs must win exactly like the same name/value
    /// pair won when it sat in the child's environment.
    #[test]
    fn an_override_in_the_lookup_wins_over_the_default() {
        let s = Settings::from_lookup(&|name| {
            (name == ENV_CHAT_ENDPOINT).then(|| "http://127.0.0.1:9999/v1".to_owned())
        });
        assert_eq!(s.chat_endpoint, "http://127.0.0.1:9999/v1");
        // And a name the lookup does not know still lands on the default.
        assert_eq!(s.chat_model, Settings::default().chat_model);
    }

    /// Set-but-blank is "unset" through the lookup too — the same rule the
    /// environment always had (`FOO=` is how people disable an override),
    /// because an `env.conf` line typed with no value must not configure an
    /// endpoint of `""`.
    #[test]
    fn a_blank_or_whitespace_override_in_the_lookup_counts_as_unset() {
        for blank in ["", "   "] {
            let s = Settings::from_lookup(&|name| {
                (name == ENV_WRITE_ENDPOINT).then(|| blank.to_owned())
            });
            assert_eq!(
                s.write_endpoint,
                Settings::default().write_endpoint,
                "blank={blank:?} must read as unset"
            );
        }
    }

    /// The recall threshold follows the same rules as every other knob: a
    /// usable value wins, junk and a blank fall back to the measured default.
    #[test]
    fn semantic_recall_threshold_reads_from_the_lookup() {
        let custom = Settings::from_lookup(&|name| {
            (name == ENV_SEMANTIC_RECALL_THRESHOLD).then(|| "0.62".to_owned())
        });
        assert_eq!(custom.semantic_recall_threshold, 0.62);

        let default = Settings::default().semantic_recall_threshold;
        for junk in ["", "  ", "not-a-number", "NaN", "Infinity"] {
            let s = Settings::from_lookup(&|name| {
                (name == ENV_SEMANTIC_RECALL_THRESHOLD).then(|| junk.to_owned())
            });
            assert_eq!(s.semantic_recall_threshold, default, "junk={junk:?}");
        }
    }

    /// The per-field fallback quirks survive the move into the lookup: a zero
    /// or unparseable timeout is ignored, and on the chat arm "ignored" means
    /// **the default**, not `None` — the asymmetry the `.or(d.chat_timeout)`
    /// line in `from_lookup` exists to keep.
    #[test]
    fn an_unusable_timeout_in_the_lookup_falls_back_to_the_default() {
        for junk in ["0", "not-a-number"] {
            let s = Settings::from_lookup(&|name| {
                (name == ENV_CHAT_TIMEOUT_SECS).then(|| junk.to_owned())
            });
            assert_eq!(
                s.chat_timeout,
                Some(DEFAULT_CHAT_TIMEOUT),
                "a rejected {junk:?} override must not drop the chat role onto \
                 the endpoint default"
            );
            // The write arm has no default of its own: there, a rejected
            // override falling through to `None` *is* the default.
            let s = Settings::from_lookup(&|name| {
                (name == ENV_WRITE_TIMEOUT_SECS).then(|| junk.to_owned())
            });
            assert_eq!(s.write_timeout, None);
        }
        // A usable override still parses, on both arms.
        let s = Settings::from_lookup(&|name| match name {
            ENV_CHAT_TIMEOUT_SECS => Some("9".to_owned()),
            ENV_WRITE_TIMEOUT_SECS => Some("7".to_owned()),
            _ => None,
        });
        assert_eq!(s.chat_timeout, Some(Duration::from_secs(9)));
        assert_eq!(s.write_timeout, Some(Duration::from_secs(7)));
    }

    /// The wrapper is really the same rules and nothing else: with the process
    /// environment as the lookup, `from_lookup` must produce the very same
    /// `Settings` as `from_env`. Asserting agreement rather than values keeps
    /// this true whatever the developer's shell exports — including nothing.
    /// (Both reads hit the same live environment; the existing env-round-trip
    /// tests above already accept the narrow race this leaves with them.)
    #[test]
    fn the_env_wrapper_and_the_lookup_agree_on_the_process_environment() {
        let via_process = Settings::from_env();
        let via_lookup = Settings::from_lookup(&|name| std::env::var(name).ok());
        assert_eq!(via_process, via_lookup);
    }

    /// The three knobs that refuse the environment must refuse the lookup as
    /// hard: a host that offers a settle wait or a backoff gets the same
    /// answer a user editing their shell profile always got — none. These
    /// names have no `ENV_*` constant precisely because nothing reads them;
    /// offering the plausible spellings is the point of this test.
    #[test]
    fn the_lookup_cannot_override_the_three_exempt_knobs() {
        let offered: &[&str] = &[
            "DIORAMA_STATE_SETTLE_WAIT",
            "DIORAMA_QUEUE_RETRY_BASE_DELAY_MS",
            "DIORAMA_QUEUE_RETRY_MAX_BACKOFF_SECS",
        ];
        let s = Settings::from_lookup(&|name| offered.contains(&name).then(|| "1".to_owned()));
        let d = Settings::default();
        assert_eq!(s.state_settle_wait, d.state_settle_wait);
        assert_eq!(s.queue_retry_base_delay, d.queue_retry_base_delay);
        assert_eq!(s.queue_retry_max_backoff, d.queue_retry_max_backoff);
    }

    /// The parser is the one the settings page writes against, and it is
    /// forgiving in exactly the way this file needs: a hand-added comment or a
    /// stray `export` with no `=` must not stop a conversation from starting.
    #[test]
    fn env_conf_parses_export_lines_and_skips_everything_else() {
        let content = "\
# a hand-added comment
export DIORAMA_CHAT_MODEL=\"sensenova-6.8-flash-lite\"
  export DIORAMA_HARD_CAP='9'
export DIORAMA_WORLD_NAME=云隐剑冢
not an export line
export DIORAMA_UNRESOLVED_NAME
";
        let entries = EnvConf::parse(content);
        assert_eq!(
            entries,
            vec![
                (
                    "DIORAMA_CHAT_MODEL".to_owned(),
                    "sensenova-6.8-flash-lite".to_owned()
                ),
                ("DIORAMA_HARD_CAP".to_owned(), "9".to_owned()),
                ("DIORAMA_WORLD_NAME".to_owned(), "云隐剑冢".to_owned()),
            ],
            "quotes stripped, unquoted kept, comment and value-less lines skipped"
        );
    }

    /// Saving one field must not erase keys the form has no field for. This is
    /// the regression that let a save wipe hand-added keys and comments.
    #[test]
    fn env_conf_merge_keeps_unknown_keys_and_comments() {
        let existing = "\
# hand-added comment
export DIORAMA_CHAT_MODEL=\"old-model\"
export DIORAMA_HAND_WRITTEN=\"keep-me\"

export DIORAMA_CARD_TOOL_ENABLED=\"on\"
";
        let updates = vec![(
            "DIORAMA_CHAT_MODEL".to_owned(),
            Some("new-model".to_owned()),
        )];
        let merged = EnvConf::merge(existing, &updates);
        assert!(merged.contains("# hand-added comment"), "comment survives");
        assert!(
            merged.contains("export DIORAMA_HAND_WRITTEN=\"keep-me\""),
            "unknown key survives"
        );
        assert!(
            merged.contains("export DIORAMA_CARD_TOOL_ENABLED=\"on\""),
            "key with no form field survives"
        );
        assert!(
            merged.contains("export DIORAMA_CHAT_MODEL=\"new-model\""),
            "known key replaced"
        );
        assert!(!merged.contains("old-model"), "old value gone");
    }

    /// An emptied box clears its key; a key the file lacks gets appended.
    #[test]
    fn env_conf_merge_removes_none_and_appends_new_keys() {
        let existing = "export DIORAMA_CHAT_MODEL=\"old\"\nexport DIORAMA_WORLD_NAME=\"keep\"\n";
        let updates = vec![
            ("DIORAMA_CHAT_MODEL".to_owned(), None),
            ("DIORAMA_HISTORY_WINDOW".to_owned(), Some("25".to_owned())),
        ];
        let merged = EnvConf::merge(existing, &updates);
        assert!(
            !merged.contains("DIORAMA_CHAT_MODEL"),
            "None removes the key"
        );
        assert!(
            merged.contains("export DIORAMA_WORLD_NAME=\"keep\""),
            "untouched key survives"
        );
        assert!(
            merged.contains("export DIORAMA_HISTORY_WINDOW=\"25\""),
            "absent key appended"
        );
    }

    /// Duplicates of a managed key collapse to the one new value.
    #[test]
    fn env_conf_merge_drops_duplicates_of_managed_keys() {
        let existing = "\
export DIORAMA_HARD_CAP=\"4\"
export DIORAMA_HARD_CAP=\"8\"
export DIORAMA_HARD_CAP=\"12\"
";
        let updates = vec![("DIORAMA_HARD_CAP".to_owned(), Some("6".to_owned()))];
        let merged = EnvConf::merge(existing, &updates);
        assert_eq!(
            merged.matches("DIORAMA_HARD_CAP").count(),
            1,
            "one line for the managed key"
        );
        assert!(merged.contains("export DIORAMA_HARD_CAP=\"6\""));
    }

    /// A line saved from an emptied box is the user saying "no opinion", and it
    /// must not reach the runtime as an empty endpoint.
    #[test]
    fn a_blank_value_in_env_conf_is_not_offered_as_an_override() {
        let conf = EnvConf::from_entries(EnvConf::parse(
            "export DIORAMA_CHAT_ENDPOINT=\"\"\nexport DIORAMA_CHAT_MODEL=\"   \"\n",
        ));
        assert_eq!(conf.file_value(ENV_CHAT_ENDPOINT), None);
        assert_eq!(conf.file_value(ENV_CHAT_MODEL), None);
        assert_eq!(conf.file_value("DIORAMA_NOT_A_KNOB"), None);
    }

    /// The knob this layer used to lose: a name the runtime reads that the old
    /// hand-written list in the Tauri crate did not carry.
    ///
    /// Under the list, saving one of these in the interface filled the box on
    /// the next visit and changed nothing — the page displayed a number no
    /// conversation ran with, which is the failure a list makes undetectable.
    /// There is no list any more, so what this pins is the shape of the fix:
    /// whatever pairs the file holds, the one lookup reaches every field.
    #[test]
    fn a_saved_knob_reaches_settings_without_any_list_naming_it_first() {
        let conf = EnvConf::from_entries(EnvConf::parse(
            "export DIORAMA_ROLE_ANCHOR_UNLOCK_TURN=\"3\"
export DIORAMA_SELF_WRITE_ROUNDS=\"4\"
export DIORAMA_HARD_CAP=\"12\"
export DIORAMA_DECAY_FACTOR=\"0.5\"
export DIORAMA_WORLD_NAME=\"云隐剑冢\"
export DIORAMA_UNRESOLVED_NAME=\"查无此人\"
",
        ));
        let s = Settings::from_lookup(&|name| conf.value(name));
        assert_eq!(s.role_anchor_unlock_turn, 3);
        assert_eq!(s.self_write_rounds, 4);
        assert_eq!(s.hard_cap, 12);
        assert!((s.decay_factor - 0.5).abs() < 0.001);
        assert_eq!(s.world_name, "云隐剑冢");
        assert_eq!(s.unresolved_name, "查无此人");
    }

    /// The two pacing knobs, parsed by the same rules as every other number.
    ///
    /// The zero cases are the ones worth pinning, and they point in opposite
    /// directions. `DIORAMA_HARD_CAP=0` is what a mistyped box produces and
    /// honouring it would mute every character in the session, so it falls back;
    /// `DIORAMA_DECAY_FACTOR=0` is a coherent request — one answer per user turn
    /// — so it is honoured.
    #[test]
    fn the_director_pacing_knobs_fall_back_instead_of_muting_the_cast() {
        let d = Settings::default();

        // Unparseable: both fall back.
        let s = Settings::from_lookup(&|name| match name {
            ENV_HARD_CAP => Some("not_a_number".to_owned()),
            ENV_DECAY_FACTOR => Some("not_a_float".to_owned()),
            _ => None,
        });
        assert_eq!(s.hard_cap, d.hard_cap);
        assert!((s.decay_factor - d.decay_factor).abs() < 0.001);

        // A zero ceiling is treated as the same mistake: no character may speak.
        let s = Settings::from_lookup(&|name| (name == ENV_HARD_CAP).then(|| "0".to_owned()));
        assert_eq!(s.hard_cap, d.hard_cap);

        // A zero *factor* is not a mistake, so it is kept rather than discarded.
        let s = Settings::from_lookup(&|name| (name == ENV_DECAY_FACTOR).then(|| "0".to_owned()));
        assert!((s.decay_factor - 0.0).abs() < 0.001);
    }

    /// The file is asked first, for every knob — which is the whole precedence
    /// rule, stated once and in one place.
    #[test]
    fn the_file_is_asked_before_the_environment_for_every_knob() {
        // Every name the settings page can write, including the two the page
        // wrote to a file nothing read: `DIORAMA_HARD_CAP` and
        // `DIORAMA_DECAY_FACTOR` are `Settings` fields now, and a knob is only
        // covered if it is in this list.
        let names: &[&str] = &[
            ENV_WRITE_ENDPOINT,
            ENV_WRITE_MODEL,
            ENV_CHAT_ENDPOINT,
            ENV_CHAT_MODEL,
            ENV_CHAT_THINKING,
            ENV_CARD_THINKING,
            ENV_CARD_TOOL_ENABLED,
            ENV_STATE_ENABLED,
            ENV_DIRECTOR_ENABLED,
            ENV_DIVERGENCE_THRESHOLD,
            ENV_SELF_WRITE_ROUNDS,
            ENV_ROLE_ANCHOR_UNLOCK_TURN,
            ENV_HISTORY_WINDOW,
            ENV_HISTORY_RECORDS_PER_TURN,
            ENV_HARD_CAP,
            ENV_DECAY_FACTOR,
            ENV_DIRECTOR_ENDPOINT,
            ENV_DIRECTOR_MODEL,
            ENV_STATE_ENDPOINT,
            ENV_STATE_MODEL,
            ENV_REPLY_STRATEGY,
            ENV_WORLD_NAME,
            ENV_UNRESOLVED_NAME,
        ];
        let conf = EnvConf::from_entries(
            names
                .iter()
                .map(|name| ((*name).to_owned(), "from-the-file".to_owned()))
                .collect(),
        );
        for name in names {
            assert_eq!(
                conf.value(name).as_deref(),
                Some("from-the-file"),
                "{name} answered by the file must not fall through to the \
                 environment — `value` asks the file and only reaches the \
                 environment when the file says nothing"
            );
        }
    }

    /// The reader and the writer of `env.conf` must point at one file; two
    /// parsers of the same name is how a saved setting goes missing.
    #[test]
    fn the_settings_file_is_named_by_the_path_rule() {
        assert_eq!(EnvConf::FILE, dio_core::paths::DEFAULT_ENV_FILE);
        // A machine with no resolvable config root is a `paths` failure rather
        // than a wrong name, so only assert the component when there is a root.
        if let Ok(path) = EnvConf::path() {
            assert_eq!(
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned()),
                Some(EnvConf::FILE.to_owned()),
                "the reader must point at the file the settings page writes"
            );
        }
    }

    #[test]
    fn lane_switches_default_on_and_only_an_exact_false_turns_them_off() {
        let base = Settings::default();
        assert!(base.state_enabled && base.director_enabled);
        for (raw, want) in [
            ("false", false),
            ("FALSE", false),
            (" false ", false),
            ("true", true),
            ("off", true),
        ] {
            let s = Settings::from_lookup(&|name: &str| {
                (name == ENV_STATE_ENABLED || name == ENV_DIRECTOR_ENABLED).then(|| raw.to_owned())
            });
            assert_eq!(s.state_enabled, want, "state {raw:?}");
            assert_eq!(s.director_enabled, want, "director {raw:?}");
        }
    }
}
