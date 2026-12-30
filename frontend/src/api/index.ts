/**
 * Diorama 前端到 Tauri 后端的 API 调用契约。
 *
 * 所有 invoke 调用集中在这里，不散落在各个组件里。
 * 组件只 import 这些函数，不直接调 invoke。
 *
 * 每个函数对应 src-tauri/src/lib.rs 里的一个 #[tauri::command]。
 * 参数和返回类型必须与 Rust 侧一致。
 */
import { invoke } from "@tauri-apps/api/core";

/**
 * 没有正在运行的那一局时后端回的**状态**，不是错误。
 *
 * 与 `frontend/src-tauri/src/lib.rs` 的 `NO_ACTIVE_SESSION` 逐字一致：
 * 改一边必须改另一边，两处都是拿它做字符串比对（`useNarrativeStream`、
 * `MapApprovalPanel`），比对不上会被当成真错误弹给用户。
 */
export const NO_ACTIVE_SESSION = "未进入世界";
import type { CharacterCardData } from "../character/types";
import type { Message } from "../types/Message";
import type { ToolCallMeta } from "../types/ToolCallMeta";
import type { MemoryDto } from "../types/MemoryDto";
import type { RetrievalAttributionDto } from "../types/RetrievalAttributionDto";
import type { BgJobOutcomeDto } from "../types/BgJobOutcomeDto";
import type { SceneTreeDto } from "../types/SceneTreeDto";

// ─── 角色卡 ───

export async function getCharacterCard(
  characterId: string,
  cardsDir?: string,
): Promise<CharacterCardData> {
  return invoke<CharacterCardData>("get_character_card", { characterId, ...(cardsDir ? { cardsDir } : {}) });
}

export async function editCardField(
  characterId: string,
  field: string,
  value: string,
): Promise<{ version: number; warnings: { field: string; message: string }[] }> {
  return invoke("edit_card_field", { characterId, field, value });
}

/**
 * 会话卡实例 —— 一个会话对某个角色持有的工作副本（后端 `SessionCardInstanceDto`）。
 *
 * 和链上角色卡的区别全在 `tag`：内容还和 base 版本一致就是 `v{n}`，漂了
 * （被这一局改过 / 评估过）就是 `detached`。`base_version` 是它声称的出处，
 * detached 时只说明「上次对齐到哪」，不是内容的身份。
 */
export interface SessionCardInstanceDto {
  character_id: string;
  base_version: number;
  tag: string;
  card: CharacterCardData;
  warnings: { field: string; message: string }[];
}

/**
 * 读这一局对该角色的卡实例。
 *
 * 先发起对话才有实例（bind 路径建它）—— 后端没有实例时报错，界面据此提示，
 * 不显示一张和这个角色无关的空卡。
 */
export async function getSessionCardInstance(characterId: string): Promise<SessionCardInstanceDto> {
  return invoke<SessionCardInstanceDto>("get_session_card_instance", { characterId });
}

/**
 * 把这一局的实例变基到链上某个版本：卡体换成目标版本，`base_version` 移到目标，
 * `tag` 重新推导。全局链不动 —— 变基只搬这一局的副本。
 */
export async function rebaseSessionCardInstance(
  characterId: string,
  targetVersion: number,
): Promise<SessionCardInstanceDto> {
  return invoke<SessionCardInstanceDto>("rebase_session_card_instance", {
    characterId,
    targetVersion,
  });
}

/**
 * 手动改实例的一个字段。
 *
 * 和 `editCardField` 是两件事：链不动，只有这一局的副本动，`base_version`
 * 也不动 —— 于是 `tag` 大概率读成 `detached`。返回的 warnings 是这次改动的
 * 后果（改身份字段会牵动旧记忆），照原样显示。
 */
export async function editSessionCardInstanceField(
  characterId: string,
  field: string,
  value: string,
): Promise<SessionCardInstanceDto> {
  return invoke<SessionCardInstanceDto>("edit_session_card_instance_field", {
    characterId,
    field,
    value,
  });
}

/** 版本链上的一条 revision（后端 `CardVersionView`，不含卡体）。 */
export interface CardVersionDto {
  version: number;
  parent: number | null;
  content_hash: string;
  reason: string;
  source_turn_ids: string[];
  /** Unix 毫秒。 */
  recorded_at: number;
  changes: { field: string; before: string | null; after: string | null }[];
  is_head: boolean;
}

export async function getCardHistory(characterId: string): Promise<CardVersionDto[]> {
  return invoke<CardVersionDto[]>("get_card_history", { characterId });
}

export async function compareCardVersions(
  characterId: string,
  from: number,
  to: number,
): Promise<{ field: string; before: string | null; after: string | null }[]> {
  return invoke("compare_card_versions", { characterId, from, to });
}

/**
 * 把卡片回滚到某个版本 —— 追加一条新 revision，不抹历史。
 *
 * 立绘感知：目标世代的图会从归档恢复回来（恢复不了会在返回的报告里明说）。
 * `reason` 决定这条回滚在审计里怎么署名；从立绘管理发起时以 `portrait` 开头，
 * 后端就靠它定位「目标之后第一条立绘变更」是哪一代归档取代的。
 */
export async function rollbackCardVersion(
  characterId: string,
  targetVersion: number,
  reason: string,
): Promise<string> {
  return invoke<string>("rollback_card_version", { characterId, targetVersion, reason });
}

export async function createCharacter(params: {
  cardsDir: string;
  name: string;
  species: string;
  coreIdentity: string;
  corePersonality: string[];
  corePrinciples: string[];
  roleAnchors: string[];
  longTermGoals: string[];
  gender: string;
}): Promise<{ character_id: string; name: string; species: string }> {
  return invoke("create_character", params);
}

export async function getCharacterAvatar(characterId: string): Promise<string | null> {
  return invoke<string | null>("get_character_avatar", { characterId });
}

/**
 * 方形头像（`extensions.avatar_ref` 指向的 1:1 图）的 data URL。
 * 聊天气泡、左栏、角色列表都用它，保证每个面都显示同一张取景好的头像。
 * 没有头像 ref 时返回空串。
 */
export async function getCharacterExpression(characterId: string, emotionalState?: string): Promise<string> {
  return invoke<string>("get_character_expression", { characterId, emotionalState: emotionalState ?? null });
}

/** 保存标准标签 → 图片（data URL）映射；空映射清空回退。 */
/** 某角色现有表情映射：标准标签 → 图片 data URL。 */
export async function getCharacterExpressions(characterId: string): Promise<Record<string, string>> {
  return invoke("get_character_expressions", { characterId });
}

export async function saveCharacterExpressions(characterId: string, images: Record<string, string>): Promise<void> {
  return invoke<void>("save_character_expressions", { characterId, images });
}

export async function getCharacterAvatarSquare(characterId: string): Promise<string> {
  return invoke<string>("get_character_avatar_square", { characterId });
}

/**
 * 原图（`extensions.raw_ref`）的 data URL。裁剪器总是对它开：烤好的立绘/头像是
 * 派生品，不是重裁的合法来源。没有 raw ref 时返回 `null`。
 */
// ── 语音一路 ──

/** 一种语气下的读法（括号里出现任一关键词就用它）。字段与 `dio_tts::ToneVariant` 一致。 */
export interface ToneVariantDto {
  name: string;
  keywords: string[];
  voice?: string | null;
  speed?: number | null;
  instructions?: string | null;
  extra?: Record<string, unknown>;
}

/** 一种情绪下的读法。字段与 `dio_tts::EmotionReading` 一致。 */
export interface EmotionReadingDto {
  voice?: string | null;
  speed?: number | null;
  instructions?: string | null;
  extra?: Record<string, unknown>;
}

/** 角色音色。字段与 `dio_tts::VoiceProfile` 一致。 */
export interface VoiceProfileDto {
  voice: string;
  model?: string | null;
  speed?: number | null;
  instructions?: string | null;
  tone_as_instructions?: boolean;
  extra?: Record<string, unknown>;
  tones?: ToneVariantDto[];
  /** 情绪标签（小写英文）→ 读法；没有的标签用默认。 */
  emotions?: Record<string, EmotionReadingDto>;
}

export interface TtsStatusDto {
  enabled: boolean;
  autoplay: boolean;
}

export interface TtsSegmentDto {
  text: string;
  cue: string;
}

export interface TtsAudioDto {
  data_url: string;
  tone: string | null;
  /** 用上的情绪标签。 */
  emotion: string | null;
  /** 换过的声音没读出来、退回默认时的说明。 */
  fallback: string | null;
  cached: boolean;
}

export async function ttsStatus(): Promise<TtsStatusDto> {
  return invoke<TtsStatusDto>("tts_status");
}

export async function getCharacterVoice(characterId: string): Promise<VoiceProfileDto | null> {
  return invoke<VoiceProfileDto | null>("get_character_voice", { characterId });
}

export async function saveCharacterVoice(characterId: string, profile: VoiceProfileDto | null): Promise<void> {
  return invoke<void>("save_character_voice", { characterId, profile });
}

export async function ttsSegments(text: string): Promise<TtsSegmentDto[]> {
  return invoke<TtsSegmentDto[]>("tts_segments", { text });
}

/**
 * 合成一段。给 `profile` = 试听未保存的音色（不走缓存）。`emotionalState` 不给时
 * 后端读这个角色在当前世界里的情绪。
 */
export async function ttsSpeak(
  characterId: string,
  text: string,
  cue: string,
  options: { profile?: VoiceProfileDto; emotionalState?: string; callId?: string } = {},
): Promise<TtsAudioDto> {
  return invoke<TtsAudioDto>("tts_speak", {
    characterId,
    text,
    cue,
    emotionalState: options.emotionalState ?? null,
    profile: options.profile ?? null,
    callId: options.callId ?? null,
  });
}

export async function getCharacterPortraitRaw(characterId: string): Promise<string | null> {
  const url = await invoke<string>("get_character_portrait_raw", { characterId });
  return url === "" ? null : url;
}

/**
 * 把角色的原图 / 立绘 / 方形头像落进角色卡目录，并让卡片 ref 指向它们。
 *
 * `raw` / `portrait` / `avatar` 各取三态：`null` = 不动；`""` = 清除；
 * `data:...;base64,...` = 写入。这是一次「改角色」：保存即在版本链上记一笔
 * revision（`reason` 如「portrait: 保存立绘」），被取代的一代整体归档进
 * `{id}_old/v{n}/`（n = 本次 revision 版本号）。
 *
 * `portraitCrop` / `avatarCrop` 是该次保存的完整取景框状态（`null` = 移除），
 * 写进 `extensions.portrait_crop` / `avatar_crop` 并随 revision 快照——回滚即恢复。
 */
export async function saveCharacterPortrait(
  characterId: string,
  raw: string | null,
  portrait: string | null,
  avatar: string | null,
  portraitCrop: unknown | null,
  avatarCrop: unknown | null,
  reason: string,
): Promise<{
  summary: {
    raw_ref: string | null;
    profile_image_ref: string | null;
    avatar_ref: string | null;
    version: number;
  };
  archived_into: number | null;
}> {
  return invoke("save_character_portrait", {
    characterId,
    raw,
    portrait,
    avatar,
    portraitCrop,
    avatarCrop,
    reason,
  });
}

/** 立绘版本链里的一代。`card_version`/`reason`/`recorded_at` 为 null 的是旧实现（无 manifest）归档的。 */
export interface PortraitVersionDto {
  /** 归档目录号 `v{n}`（删除用它）。 */
  version: number;
  /** 取代这一代的那条 revision 版本号（回滚用它）；旧归档为 null。 */
  card_version: number | null;
  /** 那条 revision 的 reason。 */
  reason: string | null;
  /** 那条 revision 的记录时间（毫秒）。 */
  recorded_at: number | null;
  raw: string | null;
  portrait: string | null;
  avatar: string | null;
}

/** 列出某角色被归档的立绘版本（每次保存归档的一代），从旧到新。 */
export async function listPortraitVersions(characterId: string): Promise<PortraitVersionDto[]> {
  return invoke<PortraitVersionDto[]>("list_character_portrait_versions", { characterId });
}

/** 删掉某一代立绘版本（整个 `{id}_old/v{n}/`）；当前那代不受影响。 */
export async function deletePortraitVersion(characterId: string, version: number): Promise<void> {
  return invoke("delete_character_portrait_version", { characterId, version });
}

export async function getPortraitHue(characterId: string): Promise<{ hue: number | null }> {
  return invoke("get_portrait_hue", { characterId });
}

// ─── 角色列表 ───

/** 后端 `CharacterCardSummary` 的真实形状。 */
export interface CharacterSummaryDto {
  character_id: string;
  name: string;
  species: string;
  /** 在本次会话配置里；与健康状态无关。 */
  active: boolean;
}

export async function listCharacters(cardsDir: string): Promise<CharacterSummaryDto[]> {
  return invoke<CharacterSummaryDto[]>("list_characters", { cardsDir });
}

/**
 * 场景页「移动」：把角色挪到 `path`（`界/域/场[/处]`）。按 `sessionId` 落到那个
 * 世界 —— 给没有对话进程在跑的世界用；正在跑的世界走 `/move`。
 */
export async function moveCharacterTo(
  sessionId: string,
  characterId: string,
  path: string,
): Promise<void> {
  return invoke<void>("move_character_to", { sessionId, characterId, path });
}

export async function updateCharacterPosition(
  characterId: string,
  realm: string,
  zone: string,
  scene: string,
  detail: string,
): Promise<void> {
  return invoke<void>("update_character_position", { characterId, realm, zone, scene, detail });
}

/**
 * 角色状态页的随身关系动作。对象是**当前世界的玩家**：追随玩家、寄宿在玩家
 * 身上。规矩（现身从属于寄宿等）与斜杠命令同一套，违反时整条命令报错、库不动。
 * `on` 只对 `allow_leave` / `allow_manifest` 有意义。
 */
export async function updateCharacterCompanion(
  characterId: string,
  action: CompanionAction,
  on?: boolean,
): Promise<void> {
  return invoke<void>("update_character_companion", { characterId, action, on });
}

export async function updateCharacterHealth(
  characterId: string,
  health: string,
): Promise<void> {
  return invoke<void>("update_character_health", { characterId, health });
}

// ─── 会话 ───

/**
 * 后端 `SessionSummary` 的真实形状（crates/dio_app/src/session.rs）。
 *
 * `title` 是世界名（「世界1」），两个时间列是**墙钟**毫秒 epoch
 * （不是故事内时间 —— 故事内时间在库里恒为空）。没有时间的会话排在最后，
 * 不编一个时间给它。
 */
export interface SessionSummaryDto {
  session_id: string;
  turn_count: number;
  /** 世界名。 */
  title: string;
  /** 最后一条用户发言的墙钟毫秒 epoch；null = 从来没有过用户发言。 */
  last_user_message_at: number | null;
  /** 最后一条角色回复的墙钟毫秒 epoch；null = 从来没有过角色回复。 */
  last_reply_at: number | null;
}

export async function listSessions(): Promise<SessionSummaryDto[]> {
  const rows = await invoke<SessionSummaryDto[]>("list_sessions", {});
  return rows ?? [];
}

export async function sendMessage(message: string): Promise<string> {
  return invoke<string>("send_message", { message });
}

/**
 * 「帮我回复」：让对话那一路模型替玩家写一句，交给输入框。
 *
 * **不写库、不算一轮**：它读的是界面上看得见的历史，产物是一句建议 ——
 * 用户可能改、可能删、也可能不发。所以这条命令不经过对话循环。
 *
 * 失败原样抛出（连不上、没配密钥），由调用方显示：编一句话顶上，用户会把它
 * 当成模型给的建议发出去，而真正的问题一句都不会提。
 */
export async function draftUserReply(sessionId: string, callId?: string): Promise<string> {
  return invoke<string>("draft_user_reply", { sessionId, callId: callId ?? null });
}

/** 「帮我回复」的灵感卡片：一次几句备选（默认三句）。 */
export async function draftUserReplies(sessionId: string, count?: number, callId?: string): Promise<string[]> {
  return invoke<string[]>("draft_user_replies", { sessionId, count: count ?? null, callId: callId ?? null });
}

// ─── 图片 ───

/** 落盘之后的一张图。 */
export interface StagedImageDto {
  path: string;
  sha256: string;
  media_type: string;
  width: number;
  height: number;
}

/**
 * 把一张图写进世界目录，返回它的路径与尺寸。
 *
 * `dataBase64` 是 data URL 里逗号之后那一段。**不传字节数组**：几 MB 的数组要
 * 走一遍 JSON，而 base64 本来就是同一份数据的另一种写法。
 */
export async function stageImage(
  sessionId: string,
  dataBase64: string,
  mediaType: string,
  width: number,
  height: number,
): Promise<StagedImageDto> {
  return invoke<StagedImageDto>("stage_image", {
    sessionId,
    dataBase64,
    mediaType,
    width,
    height,
  });
}

/**
 * 读一张已落盘的图，返回 data URL（界面懒加载用）。
 *
 * 失败原样抛出：图被手工删掉时，界面上应该看到「这张图打不开」，而不是一片空白。
 */
export async function readImageDataUrl(sessionId: string, path: string): Promise<string> {
  return invoke<string>("read_attachment_data_url", { sessionId, path });
}

/**
 * 附件声明行：`\u{1}attach {json}`。
 *
 * 与后端 `chat::ATTACH_PREFIX` 同一字面值。控制字符用户打不出来，所以它不会与
 * 正常发言或斜杠命令撞车。声明本身不是发言：不写库、不推进轮次。
 */
export function attachmentLine(image: StagedImageDto): string {
  return `\u0001attach ${JSON.stringify({
    path: image.path,
    sha256: image.sha256,
    media_type: image.media_type,
    width: image.width,
    height: image.height,
  })}`;
}

// ─── 修改这句台词 ───

/**
 * 生成几句候选台词。
 *
 * `count` 为空时用设置里的条数（设置页「修改候选」）；后端拿到 `0` 会**直接返回
 * 空数组**，一次请求都不发 —— 「不自动生成」是后端的判断，不是前端少调一次。
 *
 * `speaker`：编辑框里换了说话人时传新说话人的 id，候选按他的名字与视角生成；
 * 不传 = 原说话人。
 */
export async function replyCandidates(
  sessionId: string,
  turnId: string,
  count?: number,
  callId?: string,
  speaker?: string,
): Promise<string[]> {
  return invoke<string[]>("reply_candidates", {
    sessionId,
    turnId,
    count: count ?? null,
    speaker: speaker ?? null,
    callId: callId ?? null,
  });
}

/** 替换之后后台任务的下场：取消了几个还没开始的，几个已经开始所以没动。 */
export interface ReplaceReplyReportDto {
  cancelled: number;
  kept: number;
}

/**
 * 用选中的那句替换这条台词。
 *
 * 只换文案：轮次、位置、场景、这个角色的发言计数都不动。依赖这句台词、**还没
 * 开始**的后台任务被取消；已经开始的不动。
 */
export async function replaceReplyText(
  sessionId: string,
  turnId: string,
  text: string,
): Promise<ReplaceReplyReportDto> {
  return invoke<ReplaceReplyReportDto>("replace_reply_text", { sessionId, turnId, text });
}

/** 长按菜单「编辑」：手动改一句话，旧文字留作一个版本。 */
export async function editLineText(
  sessionId: string,
  turnId: string,
  text: string,
  /** 改记到这个角色名下；不传或与原说话人相同 = 不换。只对角色台词有效。 */
  speaker?: string,
): Promise<ReplaceReplyReportDto> {
  return invoke<ReplaceReplyReportDto>("edit_line_text", {
    sessionId,
    turnId,
    text,
    speaker: speaker ?? null,
  });
}

/** 多选删除的结果。 */
export interface DeleteTurnsReportDto {
  deleted: number;
  /** 删除区段连续到最后一条、中间没有跳过。 */
  tail: boolean;
  /** 角色状态因为删除变了（按记录撤回，或旧发言退回快照）。 */
  state_restored: boolean;
  /** 按记录重算后真的变了的项数。 */
  retracted?: number;
  /** 所删发言没有变化记录（撤回功能启用之前的旧发言，或本来就没改过状态）。 */
  unjournaled?: boolean;
  /** 删除时撤回是否开着。 */
  retract_enabled?: boolean;
  /** 撤掉了这一轮重跑留下的待定稿结算。 */
  deferred_cleared: boolean;
}

/** 多选「删除」：连续到末尾回滚状态快照，跳跃式只删消息。 */
export async function deleteTurns(sessionId: string, turnIds: string[]): Promise<DeleteTurnsReportDto> {
  return invoke<DeleteTurnsReportDto>("delete_turns", { sessionId, turnIds });
}

/** 一句话的一个版本。 */
export interface TurnVersionDto {
  turn_id: string;
  text: string;
  current: boolean;
}

/** 一句话的全部版本（旧→新）。 */
export async function turnVersions(sessionId: string, turnId: string): Promise<TurnVersionDto[]> {
  return invoke<TurnVersionDto[]>("turn_versions", { sessionId, turnId });
}

/** 有不止一个版本的当前行：turn_id → [第几版, 共几版]。 */
export async function versionPositions(sessionId: string): Promise<Map<string, [number, number]>> {
  const rows = await invoke<[string, number, number][]>("version_positions", { sessionId });
  return new Map((rows ?? []).map(([id, index, total]) => [id, [index, total]]));
}

/** 切到一句话的另一个版本。落库：下一次发送读到的就是这一版。 */
export async function switchTurnVersion(sessionId: string, turnId: string): Promise<ReplaceReplyReportDto> {
  return invoke<ReplaceReplyReportDto>("switch_turn_version", { sessionId, turnId });
}

/**
 * 后端 `ChatOutput` 的真实形状（src-tauri/src/lib.rs）。
 *
 * 后端返回 snake_case 且**没有** id / role / timestamp —— 直接 cast 成
 * `Message[]` 会让 `characterName` 永远是 undefined，每一句角色台词都
 * 被当成用户输入。必须显式转换，不能假类型。
 */
export interface ChatOutputDto {
  text: string;
  /** 这句话附的图；只有路径与尺寸，内容按需读。 */
  attachments?: {
    path: string;
    media_type: string;
    width: number;
    height: number;
  }[];
  character_name: string | null;
  turn_id: string | null;
  speaker_id: string | null;
  /** 这条消息落下时记录的地点，形如「冥界/渡口/石阶」；空串 = 当时没人记录位置。 */
  scene: string;
}

/** 后端 `get_chat_status` 的返回。 */
export interface ChatStatusDto {
  running: boolean;
  session_id: string | null;
  /** 本次会话的角色名册：思考点显示名字用，不靠消息回溯。 */
  roster: { character_id: string; name: string }[];
}

/**
 * 后端 `ChatOutput` 里混进来的**非台词**占位符。
 *
 * 真实 store 里存在这类历史行（数据根目录下 memory.db 的 turns 表里有
 * `[role_reply]`），它们是早期的模板/协议标记，不是任何角色说的话。
 * 把它们当台词渲染就是把内部标记印在舞台上 —— 过滤掉，不是「数据的事实」。
 *
 * 判定从紧：整行恰好等于占位符才算，避免误杀角色真的说了方括号内容
 * （例如 `[鬼差不语]` 那种是叙事，不是协议）。
 */
const NON_LINE_PLACEHOLDERS = new Set(["[role_reply]"]);

/** 这一行是不是协议/模板占位符，而不是台词。 */
export function isPlaceholderLine(text: string): boolean {
  return NON_LINE_PLACEHOLDERS.has(text.trim());
}

/**
 * 把后端的一行历史转成前端 `Message`；是占位符则返回 null（调用方过滤）。
 *
 * 角色名缺失（后端查不到角色卡）时 `characterName` 为 undefined，渲染层
 * 显示「未知角色」——**绝不**把 `char_xxx` 这种 id 当名字显示给用户。
 */
export function chatOutputToMessage(dto: ChatOutputDto, index: number): Message | null {
  if (isPlaceholderLine(dto.text)) return null;
  const isUser = dto.speaker_id == null && dto.character_name == null;
  return {
    id: dto.turn_id ?? `history_${index}`,
    turn_id: dto.turn_id ?? undefined,
    role: isUser ? "user" : "character",
    text: dto.text,
    character_id: dto.speaker_id,
    characterName: dto.character_name ?? undefined,
    // 空串当没有：没有地点就不参与换场判断，不能拿「空」去比另一处。
    scene: dto.scene === "" ? undefined : dto.scene,
    // 空数组合成 undefined：没有图与「查过、确实没有」在渲染上是一回事。
    attachments: dto.attachments?.length ? dto.attachments : undefined,
    timestamp: 0,
  };
}

export async function getSessionHistory(sessionId: string): Promise<Message[]> {
  const rows = await invoke<ChatOutputDto[]>("get_session_history", { sessionId });
  return (rows ?? [])
    .map(chatOutputToMessage)
    .filter((m): m is Message => m !== null);
}

/** 一页历史：按用户发言分页。`firstSeq` 往上翻时作 `beforeSeq` 传回。 */
export interface HistoryPage {
  messages: Message[];
  hasMore: boolean;
  firstSeq: number | null;
}

/** 进世界默认最近 20 句用户发言及其后的全部行；`beforeSeq` 给了就取那之前的一页。 */
export async function getSessionHistoryPage(
  sessionId: string,
  beforeSeq?: number | null,
  userRounds?: number,
): Promise<HistoryPage> {
  const page = await invoke<{ messages: ChatOutputDto[]; has_more: boolean; first_seq: number | null }>(
    "get_session_history_page",
    { sessionId, beforeSeq: beforeSeq ?? null, userRounds: userRounds ?? null },
  );
  return {
    messages: (page?.messages ?? [])
      .map(chatOutputToMessage)
      .filter((m): m is Message => m !== null),
    hasMore: page?.has_more ?? false,
    firstSeq: page?.first_seq ?? null,
  };
}

export async function getChatStatus(): Promise<ChatStatusDto> {
  return invoke<ChatStatusDto>("get_chat_status", {});
}

// ─── 开局 ───

/** 后端 `get_startup_info` 的返回：开局前可用的路径与角色。 */
export interface StartupInfoDto {
  cards_dir: string;
  store: string;
  /**
   * 配置根（`env.conf` / `keys.toml` 的父目录）。
   *
   * 由后端按 `paths` 的四级规则算出：便携包在 `<exe>/data`，Windows 在
   * `%LOCALAPPDATA%\diorama`，Linux 非便携才是 `~/.config/diorama`。
   * 界面上不要在文案里写死其中任何一个。
   */
  config_dir: string;
  /** 可选的玩家角色（`user_` 前缀）。 */
  user_cards: CharacterSummaryDto[];
  /** 可选的角色。 */
  characters: CharacterSummaryDto[];
}

/**
 * 开局前能问的东西。与 `list_characters` 的区别：后者要求 config 已存在
 * （只有 start_chat 会设），开局前调用会回 [`NO_ACTIVE_SESSION`]。
 */
export async function getStartupInfo(): Promise<StartupInfoDto> {
  return invoke<StartupInfoDto>("get_startup_info", {});
}

/** 后端 `start_chat` 的入参（Rust `ChatConfig`）。 */
export interface StartChatParams {
  store: string;
  /** 空字符串 = 开新故事；否则续上这个会话。 */
  session: string;
  user: string;
  /** 允许带位置后缀，形如 `char_00000003@冥界:渡口:石阶:角落`。 */
  characters: string[];
  cards_dir: string;
  window?: number | null;
  /** 新建世界时指定的标题；留空时沿用设置项或自动分配。 */
  world_name?: string | null;
}

export async function startChat(params: StartChatParams): Promise<string> {
  return invoke<string>("start_chat", { config: params });
}

// ─── 世界 ───

export async function getWorldState(): Promise<unknown> {
  return invoke("get_world_state", {});
}

/**
 * 新建一个场景节点（地图上的地点）。
 *
 * 场景可以空着：节点先存在，角色站不站上去是另一件事。`parentPath` 为空 =
 * 新建一个界；最深到第 4 层（处）之下不能再建。`sessionId` 不传 = 运行会话。
 */
export async function createSceneNode(
  parentPath: string,
  name: string,
  sessionId?: string | null,
): Promise<string> {
  return invoke<string>("create_scene_node", {
    parentPath,
    name,
    sessionId: sessionId ?? undefined,
  });
}

/**
 * 删除一个场景节点（连同它的子节点）。子树上有角色时后端会拒绝 ——
 * 位置是按名字记的，人还站在旧名上时删节点等于撒谎。
 */
export async function deleteSceneNode(
  path: string,
  sessionId?: string | null,
): Promise<string> {
  return invoke<string>("delete_scene_node", {
    path,
    sessionId: sessionId ?? undefined,
  });
}

export async function getSceneTree(sessionId?: string | null): Promise<SceneTreeDto> {
  // `sessionId`：按会话读（场景管理页的会话列表）。不传 = 运行配置的会话。
  return invoke<SceneTreeDto>("get_scene_tree", { sessionId: sessionId ?? undefined });
}

/**
 * 改一个场景节点的名字（界/域/场/处）。
 *
 * 级联（当前位置、历史轨迹、消息地点、簇路径、排队中的移动路径、地图同名
 * 节点）在后端同一个事务里完成；`path` 传节点的整条 `node_id`。
 */
export async function renamePlace(
  level: number,
  path: string,
  newName: string,
  sessionId?: string | null,
): Promise<string> {
  // `sessionId`：改哪个会话的位置。不传 = 运行配置的会话（旧调用兼容）。
  return invoke<string>("rename_place", {
    level,
    path,
    newName,
    sessionId: sessionId ?? undefined,
  });
}

/**
 * 设一个处（第四级地点）是否与上层互通。默认隔音：处里的人和所在场景的人互相
 * 听不见。`path` 传节点的整条 `node_id`；下一个回合起生效。
 */
export async function setPlaceOpenToParent(
  path: string,
  open: boolean,
  sessionId?: string | null,
): Promise<string> {
  return invoke<string>("set_place_open_to_parent", {
    path,
    open,
    sessionId: sessionId ?? undefined,
  });
}

/** 「测试连接」的结果：一句结论、耗时，语音一路另带可播放的音频。 */
export interface LaneProbeDto {
  summary: string;
  millis: number;
  audio?: string;
}

/** 用某一路已保存的设置发一次最短的请求，看通不通。语音一路可指定试读的声音。 */
export async function tryLane(lane: string, voice?: string): Promise<LaneProbeDto> {
  return invoke<LaneProbeDto>("try_lane", { lane, voice: voice || undefined });
}

export async function getStoryRuler(): Promise<unknown> {
  return invoke("get_story_ruler", {});
}

/**
 * 一个世界的设定集（按 session 读：左列选的是哪个世界，读的就是哪个）。
 *
 * 返回值来自跨进程边界，形状不可信：装配错一份（例如错给成数组）会让
 * `chapters.map` 抛 `TypeError: Cannot read properties of undefined`，
 * 而那句话是给日志看的，不能出现在界面上。这里先验形状，不符合就抛
 * 一句能直接展示的中文，调用方不必再自己猜。
 */
export async function getWorldLorebook(sessionId: string): Promise<WorldViewDto> {
  const raw = await invoke<unknown>("get_world_lorebook", { sessionId });
  if (!raw || typeof raw !== "object") throw new Error("返回的数据不完整");
  const view = raw as Partial<WorldViewDto>;
  if (!Array.isArray(view.chapters) || !Array.isArray(view.history)) {
    throw new Error("返回的数据不完整");
  }
  return {
    present: view.present === true,
    chapters: view.chapters,
    enabled: view.enabled ?? {},
    history: view.history,
  };
}

export async function setWorldLorebook(
  sessionId: string,
  params: { canon: string; rules: string | null; reason: string },
): Promise<number> {
  return invoke<number>("set_world_lorebook", { sessionId, ...params });
}

export async function revertWorldLorebook(
  sessionId: string,
  to: number,
  reason: string,
): Promise<number> {
  return invoke<number>("revert_world_lorebook", { sessionId, to, reason });
}

/** 安排一次重播：只对传进来的那个世界生效。 */
export async function armWorldReplay(sessionId: string): Promise<void> {
  return invoke<void>("arm_world_replay", { sessionId });
}

// ─── 世界设定（章节树）───

/**
 * 后端 `WorldEntry`（`lore_ui.rs`）的真实形状。
 *
 * `enabled` 是**这一版里**的开关（历史版本里它记的是当时的状态），不是
 * 运行时开关 —— 运行时开关在 `WorldView.enabled` 里，按 entry id 索引。
 */
export interface WorldEntryDto {
  id: string;
  name: string;
  content: string;
  keys: string[];
  enabled: boolean;
}

export interface WorldChapterDto {
  id: string;
  title: string;
  entries: WorldEntryDto[];
}

/** 后端 `WorldVersion`：一条历史版本（含当时的章节树）。 */
export interface WorldVersionDto {
  version: number;
  parent: number | null;
  chapters: WorldChapterDto[];
  reason: string;
  /** Unix 秒。 */
  recorded_at: number;
}

/**
 * 后端 `WorldView`：现在的世界 + 运行时开关 + 版本链。
 *
 * `present` 为 false = 这个世界还没写过（和「写了空世界」不是一回事）。
 * `enabled` 按 entry id 索引，缺键 = 开（后端默认开）。
 */
export interface WorldViewDto {
  present: boolean;
  chapters: WorldChapterDto[];
  enabled: Record<string, boolean>;
  /** 最新在前。 */
  history: WorldVersionDto[];
}

/** 写侧条目：id 为空 = 新增（后端发号），非空 = 沿用（开关才找得到它）。 */
export interface WorldEntryInputDto {
  id: string;
  name: string;
  content: string;
  keys: string[];
}

/** 写侧章节：同 `WorldEntryInputDto` 的 id 规则。 */
export interface WorldChapterInputDto {
  id: string;
  title: string;
  entries: WorldEntryInputDto[];
}

/**
 * 把整棵章节树写成一个新版本（`save_world_lorebook`）。
 *
 * 这是**替换**不是合并：页面发的是「应该读成什么样」。空 id 的行后端发号，
 * 已有 id 原样保留 —— 这样运行时开关（按 entry id 索引）不会在一次编辑后
 * 指向不存在的条目。返回新版本号。
 */
export async function saveWorldLorebook(
  sessionId: string,
  chapters: WorldChapterInputDto[],
  reason: string,
): Promise<number> {
  return invoke<number>("save_world_lorebook", { sessionId, chapters, reason });
}

/**
 * 开关一个条目（`set_world_entry_enabled`）—— **不写版本**。
 *
 * 开关不是编辑：它不进版本链，也不推进版本号；回退不会丢掉它。所以这个
 * 动作调完就生效，不用「保存」。
 */
export async function setWorldEntryEnabled(
  sessionId: string,
  entryId: string,
  enabled: boolean,
): Promise<void> {
  return invoke<void>("set_world_entry_enabled", { sessionId, entryId, enabled });
}

// ─── 叙事 ───

export async function groupTurns(sessionId: string, limit: number): Promise<unknown[]> {
  return invoke("group_turns", { sessionId, limit });
}

export async function getVisibilityMap(turnIds: string[]): Promise<unknown> {
  return invoke("get_visibility_map", { turnIds });
}

export async function getRetrievalAttribution(
  turnId: string,
): Promise<RetrievalAttributionDto | null> {
  return invoke<RetrievalAttributionDto | null>("get_retrieval_attribution", { turnId });
}

// ─── 地图审批 ───

/** 后端 `PendingMapChange` 的真实形状（src-tauri/src/lib.rs）。 */
export interface PendingMapChangeDto {
  id: number;
  /** 层级（1=界 … 4=处）。 */
  layer: number;
  /** 动作名（新增 / 改名 …）。 */
  action: string;
  parent_id: string;
  name: string;
  reason: string;
  proposed_at: string;
  /**
   * `"map"` = 世界地图的提议；`"move"` = 某个角色想去某个地方。
   *
   * 两种在面板上长得不一样：一个移动请求带着提出它的角色，批准了它
   * 也会把那个角色送到那儿去。
   */
  kind: string;
  /** 提出移动请求的角色 id；`kind === "map"` 时为空。 */
  requested_by: string;
}

/**
 * 待批准的地图改动。
 *
 * **要求有活跃会话** —— 没开局时后端回 [`NO_ACTIVE_SESSION`]。
 * 调用方（右栏）必须自己处理这个错误，不能弹错误框：没开局是正常状态。
 */
export async function listPendingChanges(): Promise<PendingMapChangeDto[]> {
  const rows = await invoke<PendingMapChangeDto[]>("list_pending_changes", {});
  return rows ?? [];
}

export async function approveMapChange(changeId: number): Promise<string> {
  return invoke<string>("approve_map_change", { changeId });
}

export async function rejectMapChange(changeId: number): Promise<string> {
  return invoke<string>("reject_map_change", { changeId });
}

/**
 * 改一条待审批的路径，然后批准它。
 *
 * **整条路径一起改** —— 一个"要去某个还不存在的地方"的提议，不是某一段
 * 对了，是整条路径对了或者不对；只改一段会得到一条谁也没提议过的路径。
 *
 * 后端把改后的请求写成**新的一条**，旧的那条被驳回：队列是只追加的，
 * 就地改会把"用户改过主意"这件事抹掉。新的一条留着提出者，所以批准一条
 * 改过的移动请求，移动的仍然是当初问的那个角色。
 */
export async function editMapChange(
  changeId: number,
  realm: string,
  zone: string,
  scene: string,
): Promise<string> {
  return invoke<string>("edit_map_change", { changeId, realm, zone, scene });
}

// ─── 状态提议审批 ───

/** 后端 `PendingStateChange` 的真实形状（src-tauri/src/lib.rs）。 */
export interface PendingStateChangeDto {
  id: number;
  target_id: string;
  /** `health` 或 `position`。 */
  field: string;
  before_value: string;
  after_value: string;
  reason: string;
  proposed_by: string;
  proposed_at: string;
}

/** 待审核的跨角色状态提议。没进入世界时后端回 NO_ACTIVE_SESSION。 */
export async function listPendingStateChanges(): Promise<PendingStateChangeDto[]> {
  const rows = await invoke<PendingStateChangeDto[]>("list_pending_state_changes", {});
  return rows ?? [];
}

/** 允许提议；带 editedAfter 时先改值再批准。 */
export async function approveStateChange(
  changeId: number,
  editedAfter?: string,
): Promise<string> {
  return invoke<string>("approve_state_change", { changeId, editedAfter: editedAfter ?? null });
}

export async function rejectStateChange(changeId: number): Promise<string> {
  return invoke<string>("reject_state_change", { changeId });
}

/** 交由状态模型按对话证据重新审理。 */
export async function reviewStateChangeByStateLlm(changeId: number): Promise<string> {
  return invoke<string>("review_state_change_by_state_llm", { changeId });
}

// ─── 心跳 lane（#71）───

/**
 * 右下角心跳区的一条 lane：一个不直接出话的模型此刻在干什么。
 *
 * `state` 的五个值：`idle`（灰）/ `working`（黄）/ `ok`（绿）/
 * `retrying`（黄底转圈）/ `parked`（红，搁置但保留待下次启动重放）。
 */
export interface LlmLaneDto {
  /** `memory` / `director` / `world`。 */
  id: string;
  /** 给人看的名字。 */
  name: string;
  state: string;
  /** 一行细节，空串 = 没有可说的。 */
  detail: string;
}

/**
 * 三条 lane 的**现在时**。
 *
 * 和 `llm-lane` 事件的分工：事件讲变化，这个讲现状。页面重挂载时只有这个
 * 能回答「上一次成功了吗」——事件是过去时，不会重播。
 */
export async function getLlmLanes(): Promise<LlmLaneDto[]> {
  const rows = await invoke<LlmLaneDto[]>("get_llm_lanes", {});
  return rows ?? [];
}

/** 一条导演状态迁移（明细页的时间线行）。 */
export interface DirectorTransitionDto {
  state: string;
  detail: string;
  /** Unix 毫秒。 */
  at: number;
}

/** 队列 job 的时间线行。 */
export interface LaneJobDto {
  at: number;
  status: string;
  retry_count: number;
  max_retries: number | null;
}

/** 「状态」通道的现在时：一个角色此刻的健康与位置。 */
export interface LaneNowDto {
  name: string;
  health: string;
  position: string;
}

export interface LaneTurnDto {
  speaker: string;
  body: string;
}

/** 一次处理读到的上下文（名册 + 它看的对话）。 */
export interface LaneContextDto {
  participants: string[];
  turns: LaneTurnDto[];
}

/** hover 给摘要，点击给这个（#71）。 */
export interface LaneDetailDto {
  id: string;
  transitions: DirectorTransitionDto[];
  jobs: LaneJobDto[];
  now: LaneNowDto[];
  context: LaneContextDto | null;
}

/**
 * 一条 lane 的明细。
 *
 * 数据源三条不一样：导演的迁移史在应用内存里（重启即清）；两条队列通道的
 * 时间线和上下文（名册 + 它读的对话）来自队列表；「状态」通道的现在时是
 * 各角色此刻的健康与位置。
 */
export async function getLaneDetail(id: string): Promise<LaneDetailDto> {
  return invoke<LaneDetailDto>("get_lane_detail", { id });
}

// ─── 后台任务结算 ───

/**
 * 最近的后台任务结算（`get_recent_outcomes`）。
 *
 * 同样**要求有活跃会话**（它从 store 旁边的 jobs.db 读）。
 */
export async function getRecentOutcomes(limit: number): Promise<BgJobOutcomeDto[]> {
  const rows = await invoke<BgJobOutcomeDto[]>("get_recent_outcomes", { limit });
  return rows ?? [];
}

/**
 * 发言统计：谁在这段窗口里说了多少次。
 *
 * 后端返回的是 `Vec<(String, u32)>` —— **tuple 不是对象**。
 * 直接 cast 成 `{character_id, count}[]` 会让 `character_id` 永远是
 * undefined，所以这里显式转。前端要显示名字的话用 roster 去查 id。
 */
export interface SpeakerStatDto {
  /** 说话角色 id（char_xxx / user_xxx）。 */
  character_id: string;
  /** 窗口内的发言次数。 */
  count: number;
}

export async function getSpeakerStats(
  sessionId: string | null,
  limit: number,
): Promise<SpeakerStatDto[]> {
  const rows = await invoke<[string, number][]>("get_speaker_stats", {
    sessionId,
    limit,
  });
  return (rows ?? []).map(([character_id, count]) => ({ character_id, count }));
}

/**
 * 一条名册：这个世界里的一个角色。
 *
 * `name` 是 `null` = 角色卡不在磁盘上（角色在这个世界里，但应用报不出
 * 他的名字）。那是数据的事实，不是错误 —— 不能编一个名字顶上。
 */
export interface SessionRosterEntryDto {
  character_id: string;
  name: string | null;
  /** 存储的健康拼写：Normal / Injured / Unconscious / Sleeping / Dead。 */
  health: string;
  /** 四层位置（界/域/场/处）。占位符或全空 = 位置不可信。 */
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

/**
 * 某个会话的名册：这个世界的全部角色（`character_states` 表）。
 *
 * **不要用 `get_speaker_stats` 当名册。** 发言统计回答的是「最近一段窗口里
 * 谁说过话」—— 很久没说话的角色会掉出去，那个世界就少了人。名册表
 * 没有窗口：这个世界的谁在里面，它就答谁在里面。
 */
export async function getSessionRoster(
  sessionId: string,
): Promise<SessionRosterEntryDto[]> {
  const rows = await invoke<SessionRosterEntryDto[]>("get_session_roster", {
    sessionId,
  });
  return rows ?? [];
}

// ─── 停止对话 ───

/**
 * 杀掉正在跑的 `diorama chat` 子进程。
 *
 * 切会话前必须先调它：一个世界在跑的时候切到另一个世界，旧进程的输出
 * 会继续往界面上灌，而界面已经显示的是新世界 —— 两段历史混在一起。
 *
 * 没有进程时后端回 [`NO_ACTIVE_SESSION`]（不是错误），所以这里
 * 把那个字符串当成功处理。
 */
export async function stopChat(): Promise<string> {
  const result = await invoke<string>("stop_chat", {});
  return result ?? "Chat stopped";
}

/**
 * 停止这一轮回复，对话本身继续。
 *
 * 流式输出会立刻断开，重试等待也会提前结束；服务商不支持流式时那一次请求只能
 * 等它回来，结果作废。对话线程写一行「已停止本轮回复」后回到等待输入，
 * `chat-busy` 随之变成空闲。
 */
export async function cancelChatRound(): Promise<void> {
  await invoke<void>("cancel_chat_round", {});
}

// ─── 设置 ───

/**
 * 后端 `AppSettings`（src-tauri/src/lib.rs）的真实形状。
 *
 * **字段一个都不能少**：Rust 那边只有四个 `*_key_set` 带 `#[serde(default)]`，
 * 其余字段缺一个，`save_settings` 的反序列化就整体失败 —— 界面上表现为
 * 「保存设置失败：missing field `xxx`」，而且是在盘上什么都没写的前提下。
 * 所以这里的约定是：`getSettings()` 拿到什么就原样交回去，只改要改的那几个字段。
 */
export interface AppSettingsDto {
  // API 密钥 —— 出去的永远不是明文：已设置是掩码，没设置是空串。
  chat_api_key: string;
  write_api_key: string;
  director_api_key: string;
  state_api_key: string;
  /**
   * 车卡（自动生成角色卡）这一路的密钥。
   *
   * 与 chat 分开的一路：车卡的提示词形状和对话演出完全不同（读世界设定 +
   * 花名册，产出 JSON 卡体），共用一个模型意味着换车卡模型要连对话一起换。
   */
  card_api_key: string;
  /** 这一路是否已配好密钥（界面据此显示「已设置 / 未设置」，不必解析掩码）。 */
  chat_key_set: boolean;
  write_key_set: boolean;
  director_key_set: boolean;
  state_key_set: boolean;
  card_key_set: boolean;
  // 端点与模型
  chat_endpoint: string;
  chat_model: string;
  write_endpoint: string;
  write_model: string;
  director_endpoint: string;
  director_model: string;
  state_endpoint: string;
  state_model: string;
  /** 车卡的端点与模型。两条都空 = 没配，后端不注册 card 角色（不回退到 chat）。 */
  card_endpoint: string;
  card_model: string;
  /** 对话模型是否被提供「生成角色卡」调用。默认开，关需要显式写 `false`。 */
  card_tool_enabled: boolean;
  /** 「状态」一路是否启用。缺省视为开；关掉后不结算世界状态，连接配置保留。 */
  state_enabled?: boolean;
  /** 「导演」一路是否启用。缺省视为开；关掉后按名单顺序发言，连接配置保留。 */
  director_enabled?: boolean;
  /** `/as` 代演之后是否立刻让角色们接话。缺省视为不接。 */
  as_triggers_reply?: boolean;
  /** 角色回复末尾的「【记】」一栏（记下带走的事、看法与心情）。缺省视为开。 */
  note_slot_enabled?: boolean;
  /** 删除发言时撤回发言带来的状态变化。缺省视为开。 */
  retract_on_delete?: boolean;
  /** 撤回时位置也一并撤回；只在上一项开着时起作用。缺省视为开。 */
  retract_positions?: boolean;
  /** 导演接口：`chat` 对话模型 / `decision` 决策模型。 */
  director_api_kind?: string;
  /** 决策模型：第一名对第二名的概率倍数门槛。 */
  director_decide_ratio?: number;
  /** 决策模型：点名判定门槛（0 到 1）。 */
  director_named_threshold?: number;
  /** 决策模型：新角色判定门槛（0 到 1）。 */
  director_new_char_threshold?: number;
  /** 决策模型：两次新角色判定之间的冷却（用户回合）。 */
  director_new_char_cooldown?: number;
  /**
   * 立绘这一路（图像生成）的地址与 ComfyUI 工作流文件。空串 = 没有立绘步骤 /
   * 用内置工作流。地址、模型、超时、类型、密钥由「连接与模型」的立绘一路写入，
   * 这里只是整包回传。
   */
  portrait_endpoint: string;
  portrait_workflow: string;
  /** 立绘一路的模型 / checkpoint。 */
  portrait_model: string;
  portrait_timeout_secs: number | null;
  /** 立绘端点的类型；没有立绘端点时为空串。 */
  portrait_kind: EndpointKind | "";
  portrait_api_key: string;
  portrait_key_set: boolean;
  /** 语音一路（台词朗读）：地址、模型、超时由「连接与模型」写；格式与自动朗读在「通用」页。 */
  tts_endpoint?: string;
  tts_model?: string;
  tts_timeout_secs?: number | null;
  /** `response_format`；空 = wav。 */
  tts_format?: string;
  tts_autoplay?: boolean;
  // 超时（秒；null = 后端默认）
  chat_timeout_secs: number | null;
  write_timeout_secs: number | null;
  director_timeout_secs: number | null;
  state_timeout_secs: number | null;
  card_timeout_secs: number | null;
  // 重试
  director_max_retries: number;
  state_max_retries: number;
  director_retry_delay_ms: number;
  state_retry_delay_ms: number;
  chat_thinking: boolean;
  chat_streaming?: boolean;
  chat_temperature?: number | null;
  chat_top_p?: number | null;
  chat_max_tokens?: number | null;
  write_sampling?: LaneSamplingDto;
  director_sampling?: LaneSamplingDto;
  state_sampling?: LaneSamplingDto;
  card_sampling?: LaneSamplingDto;
  /** 角色卡一路（AI 生成角色、AI 建世界、选角）是否思考。 */
  card_thinking?: boolean;
  /**
   * 「修改这句台词」一次给几条候选；`0` = 不自动生成。
   *
   * 条数与「自动生成」是两个开关，因为它们是两笔不同的账：条数决定**一次**
   * 请求要几行，开关决定**点开面板时**要不要发这次请求。
   */
  reply_candidates: number;
  /** 打开修改面板时是否立刻生成候选。缺键 = 开，只有写死的 `false` 才关。 */
  reply_autogen: boolean;
  /** 历史图片按哪种轮次重发：`user`（默认）或 `character`。 */
  image_replay_mode: string;
  /** 保留多少轮以内的图；`0` = 只带当前轮。 */
  image_replay_rounds: number;
  /** 一个用户回合内无人发言时显示的提示。空串表示不显示，不是「没填」。 */
  no_reply_notice: string;
  /**
   * 语义召回的记忆相似度门槛。只对 bge 模型生效；e5 沿用其独立门槛。
   * 值越高召回越保守，低于门槛的记忆不进入对话。
   */
  semantic_recall_threshold: number;
  // 工具预算
  max_tool_iterations: number;
  max_tool_calls_per_iteration: number;
  hard_cap: number;
  decay_factor: number;
  divergence_threshold: number;
  /** 角色连续没有写入记忆的用户回合达到该值后补写一次；只在该角色说过话的用户回合计数。最小为 1。 */
  self_write_rounds: number;
  role_anchor_unlock_turn: number;
  /**
   * 每个角色的上下文窗口保留自己多少条发言（角色回合）。
   *
   * 窗口取三个上限里最紧的一个：这个数目的自身发言所在回合、同样数目的
   * 用户回合（不低于 10）、以及 `这个数 × history_records_per_turn` 条消息。
   * 默认为 20，即 200 条消息的上限。
   *
   * 0 是合法值（「不要历史」），后端照办，不是打字错误。
   */
  history_window: number;
  /**
   * 一个窗口回合最多携带多少条记录 —— 消息上限的倍数。
   *
   * 前两个上限数的是「回合」，而回合不是代价单位：同样 20 个用户回合，
   * 用户与一个角色在场时是 40 条，一轮有 16 条发言时是 320 条。这个数才是
   * 唯一衡量真实发送量的。
   *
   * 0 会被后端拒绝并回落到默认值（它会乘出空窗口）。
   */
  history_records_per_turn: number;
  reply_order: string;
  unresolved_name: string;
  world_name: string;
  /**
   * 删对话时是否连该世界的记忆一起删（issue #54）。默认开。
   *
   * 后端以 `DIORAMA_DELETE_MEMORIES_WITH_SESSION` 持久化；缺这个键的旧配置
   * 读回来是 `true`（默认），不是 `false`。
   */
  delete_memories_with_session: boolean;
}

/**
 * 删掉一个世界（issue #54）。
 *
 * `deleteMemories` 对应设置页的开关：true = 连这个世界的记忆一起删，
 * false = 只删掉这个世界的名字，记忆和台词留着。
 *
 * 后端会先停掉这一局的对话进程（如果删的正是当前世界），再在一个事务里删库，
 * 最后删这个世界的队列文件。返回一句给用户看的结果说明 —— 里面是**实际删掉**
 * 的行数，不是估算。
 */
export async function deleteSession(
  sessionId: string,
  deleteMemories: boolean,
): Promise<string> {
  return invoke<string>("delete_session", { sessionId, deleteMemories });
}

export async function getSettings(): Promise<AppSettingsDto> {
  return invoke<AppSettingsDto>("get_settings", {});
}

/**
 * 保存设置（含四路密钥）。
 *
 * **密钥的规则在后端，不在这里**：空串与掩码都表示「保持原值」
 * （`resolve_submitted_key`）。所以界面上把表单原样交回来是安全的。
 *
 * 密钥本身已经不在这一页编辑：一条端点一条密钥，改的是端点卡片
 * （`saveLlmRouting`）。这里的五个 `*_api_key` 只是整包回传时不丢字段。
 */
export async function saveSettings(settings: AppSettingsDto): Promise<void> {
  await invoke<void>("save_settings", { settings });
}

// ─── 端点：一条网关一条记录 ───

/**
 * 后端 `EndpointCard`（`src-tauri/src/lib.rs`）的形状。
 *
 * `api_key` **只可能是空串或掩码**：真密钥不出后端。判断「有没有存过」看它是否
 * 非空即可，不要拿它去请求。
 */
/**
 * 端点说哪种协议。文字五路只用 `openai`；立绘一路三种都能用。
 * 后端 `dio_app::endpoints::EndpointKind` 认的词。
 */
export type EndpointKind = "openai" | "comfyui" | "sdwebui";

export interface EndpointCardDto {
  id: string;
  name: string;
  base_url: string;
  api_key: string;
  /** 缺省 = `openai`：立绘一路出现之前的端点都是 OpenAI 兼容的。 */
  kind?: EndpointKind;
  /**
   * 上次探测到的模型清单，存在 `endpoints.json` 里。
   *
   * **是缓存不是承诺**：没点过探测时为空；端点连不上时保留上一次的结果，因为
   * 让下拉框在断网时变空，比显示一份旧清单更没用。
   */
  models: string[];
}

/** 各路的机器名（五路文字 + 立绘 + 语音），与后端 `Lane::parse` 认的词一致。 */
export type LaneId = "chat" | "write" | "director" | "state" | "card" | "portrait" | "tts";

/** 一路绑在哪条端点的哪个模型上。 */
export interface LaneBindingDto {
  lane: LaneId;
  /** 空串 = 这一路不启用。 */
  endpoint_id: string;
  model: string;
  /** `null` = 不写超时，用后端默认。 */
  timeout_secs: number | null;
  /** 文字通道采样；立绘一路不发送。 */
  sampling?: LaneSamplingDto;
}

/** 「保存连接配置」交出去的一张端点卡片。 */
export interface EndpointSubmissionDto {
  id: string;
  name: string;
  base_url: string;
  /** 空串或后端给回来的掩码；两者都会被后端读成「保持原值」。 */
  api_key: string;
  models: string[];
  kind: EndpointKind;
}

/** 一条文字通道的采样参数；null = 不发送该字段。 */
export interface LaneSamplingDto {
  temperature?: number | null;
  top_p?: number | null;
  max_tokens?: number | null;
}

export interface RoutingPayloadDto {
  /** 交上来的清单**就是**保存后的清单：没交的端点会被删掉。 */
  endpoints: EndpointSubmissionDto[];
  /** 只含要改的路；没交的路保持原样。 */
  lanes: LaneBindingDto[];
  /** 省略 = 不改对话思考开关。 */
  chat_thinking?: boolean;
  /** 省略 = 不改对话流式开关。 */
  chat_streaming?: boolean;
  chat_temperature?: number | null;
  chat_top_p?: number | null;
  chat_max_tokens?: number | null;
  /** 省略 = 不改角色卡思考开关。 */
  card_thinking?: boolean;
  /**
   * 要清掉密钥的端点 id。
   *
   * 单独一个字段，因为空输入框已经被「保持原值」占用了：没有它，一个存错的
   * 密钥只能被覆盖，不能被删掉。
   */
  clear_keys: string[];
}

/** 端点清单。第一次打开设置页时后端会把五路地址收成端点。 */
export async function listEndpoints(): Promise<EndpointCardDto[]> {
  return invoke<EndpointCardDto[]>("list_endpoints", {});
}

/**
 * 保存端点清单与五路绑定（`endpoints.json` + `env.conf` + `keys.toml`）。
 *
 * 一个动作写三份文件，因为界面上就是一个保存按钮：分成三个命令会出现「端点存好
 * 了、绑定没写进去」的半保存状态。
 */
export async function saveLlmRouting(payload: RoutingPayloadDto): Promise<void> {
  await invoke<void>("save_llm_routing", { payload });
}

/**
 * 问一个端点它有哪些模型。
 *
 * `apiKey` 留空（或给掩码）时用盘上这条端点的密钥 —— 界面上只有掩码，没法把真值
 * 交回来。返回空数组表示这个服务没有实现模型列表路由（404/405），不是失败：那时
 * 由用户手填模型名。连不上或密钥不对会抛错。
 */
export async function probeEndpointModels(
  baseUrl: string,
  endpointId: string | null,
  apiKey: string,
  kind: EndpointKind = "openai",
  callId?: string,
  /** `decision`：按模态过滤（OpenRouter decisions），扫决策模型专用。 */
  modality: "chat" | "decision" = "chat",
): Promise<string[]> {
  return invoke<string[]>("probe_endpoint_models", { baseUrl, endpointId, apiKey, kind, callId: callId ?? null, modality });
}

// ─── 实验性功能：语义召回模型 ───

/**
 * 后端 `SemanticModelFilesStatus`（src-tauri/src/lib.rs）的真实形状。
 *
 * `files` 是**缺失的必要文件名**，不是已安装清单；全部齐备时为空数组。
 * `bytes` 是已落盘字节数，未安装时为 0。
 */
export interface SemanticModelFilesStatus {
  installed: boolean;
  path: string | null;
  files: string[];
  bytes: number;
}

/**
 * 后端 `SemanticRuntimeStatus` 的真实形状。`variant` 只有装好动态库后才有值。
 */
export interface SemanticRuntimeStatus {
  installed: boolean;
  variant: "cpu" | "gpu" | null;
  path: string | null;
  bytes: number;
}

/**
 * 后端 `SemanticModelStatus` 的真实形状。
 *
 * `active` 回答的是「运行时是否真的启用了语义召回」，不是文件是否齐备：
 * 文件下载完但环境变量没接线时为 false。界面必须照这个值显示，不能拿
 * `model.installed && runtime.installed` 顶替。
 */
export interface SemanticModelStatus {
  platform: "desktop" | "android";
  supported: boolean;
  active: boolean;
  model: SemanticModelFilesStatus;
  runtime: SemanticRuntimeStatus;
}

/** 只读查询，绝不下载。 */
export async function getSemanticModelStatus(): Promise<SemanticModelStatus> {
  return invoke<SemanticModelStatus>("get_semantic_model_status", {});
}

/** 进行中的一场下载：界面重开时从这里恢复进度条；没有下载就是 null。 */
export interface SemanticDownloadLive {
  variant: string;
  downloaded: number;
  total: number;
}

/** 后端有没有下载在跑、到哪了（进度同时仍走 `semantic-model-progress` 事件）。 */
export async function getSemanticDownloadState(): Promise<SemanticDownloadLive | null> {
  return invoke<SemanticDownloadLive | null>("get_semantic_download_state", {});
}

/** 模型下载源：`hf` 直连 huggingface.co，`hf-mirror` 走国内镜像 hf-mirror.com。 */
export type SemanticModelSource = "hf" | "hf-mirror";

/**
 * 下载模型与运行时；进度走 `semantic-model-progress` 事件，不在返回值里。
 * 安卓只有一种运行时（Maven 上 onnxruntime-android 的 AAR），`variant` 不起作用；
 * `source` 为 `hf-mirror` 时运行时也改走阿里云 Maven 镜像。
 */
export async function downloadSemanticModel(
  variant: "cpu" | "gpu",
  source: SemanticModelSource = "hf",
): Promise<void> {
  await invoke<void>("download_semantic_model", { variant, source });
}

/** 删除模型与运行时目录；删完后续查询的 `active` 自然变 false。 */
export async function deleteSemanticModel(): Promise<void> {
  await invoke<void>("delete_semantic_model", {});
}

export interface PromptIssue {
  /** `high`：提示词会静默地不再做它的事；`medium`：值得看，但不会静默出错。 */
  severity: "high" | "medium";
  message: string;
}

export interface PromptTemplate {
  id: string;
  /** 所属模型通道：模板编辑框显示在该通道的设置页。 */
  lane: "chat" | "director" | "state" | "write" | "card";
  title: string;
  /** 下次打开对话时生效的文本：有改写就是改写，否则是默认。 */
  active: string;
  /** `builtin` 或 `override:<指纹>`。 */
  source: string;
  /** 本版本自带的默认文本，「查看默认」里显示。 */
  builtin: string;
  issues: PromptIssue[];
}

export async function listPromptTemplates(): Promise<PromptTemplate[]> {
  return invoke<PromptTemplate[]>("list_prompt_templates", {});
}

/** 保存改写，下次打开对话时生效。不拦截任何改写，返回的 issues 就是警告。 */
export async function savePromptTemplate(id: string, text: string): Promise<PromptIssue[]> {
  return invoke<PromptIssue[]>("save_prompt_template", { id, text });
}

/** 只恢复这一个提示词的默认，其他提示词的改写不动。 */
export async function resetPromptTemplate(id: string): Promise<void> {
  return invoke<void>("reset_prompt_template", { id });
}

// ─── 工具调用 ───

export async function getToolCalls(turnId: string): Promise<ToolCallMeta[]> {
  return invoke<ToolCallMeta[]>("get_tool_calls", { turnId });
}

// ─── 记忆 ───

export async function getMemories(characterId: string, sessionId?: string | null): Promise<MemoryDto[]> {
  return invoke<MemoryDto[]>("get_memories", { characterId, sessionId: sessionId ?? null });
}

/** 改一条记忆：追加一个修订版本，旧版本留在审计里。 */
export async function updateMemory(memoryId: string, content: string): Promise<void> {
  return invoke("update_memory", { memoryId, content, reason: "ui" });
}

/** 手动加一条记忆，返回新记忆的 id。 */
export async function addMemory(characterId: string, content: string, sessionId?: string | null): Promise<string> {
  return invoke<string>("add_memory", { characterId, content, sessionId: sessionId ?? null });
}

/** 删除一条记忆（软删）。 */
export async function deleteMemory(memoryId: string): Promise<void> {
  return invoke("delete_memory", { memoryId });
}

// ─── 世界管理：章节、故事书、章节记忆、世界背景 ───

/** 章节层级：1 章，2 节，3 小节。 */
export type ChapterLevel = 1 | 2 | 3;

export interface ChapterDto {
  id: string;
  level: ChapterLevel;
  /** 上级章节 id；章为空串。 */
  parent: string;
  title: string;
  summary: string;
  /** 现在读到的每句话（现行版本），按故事顺序。 */
  turn_ids: string[];
  first_seq: number | null;
  /** 摘要保存之后原文变过。 */
  summary_stale: boolean;
  /** 记忆写入之后原文变过。 */
  memory_stale: boolean;
  has_memories: boolean;
  /** 出场角色（含玩家）。 */
  cast: string[];
}

export interface ChapterLineDto {
  turn_id: string;
  seq: number;
  speaker: string;
  name: string | null;
  body: string;
}

export interface UnifiedDraftDto {
  character_id: string;
  name: string | null;
  body: string;
  updates_existing: boolean;
}

export interface ChapterWriteDto {
  character_id: string;
  created: string[];
  updated: string[];
}

export interface ChapterMemorySourceDto {
  memory_id: string;
  chapter_id: string;
  character_id: string;
  mode: "each" | "unified";
  include_private: boolean;
}

export async function listChapters(sessionId: string): Promise<ChapterDto[]> {
  return invoke<ChapterDto[]>("list_chapters", { sessionId });
}

export async function createChapter(
  sessionId: string,
  level: ChapterLevel,
  parent: string,
  title: string,
  turnIds: string[],
): Promise<string> {
  return invoke<string>("create_chapter", { sessionId, level, parent, title, turnIds });
}

export async function renameChapter(chapterId: string, title: string): Promise<void> {
  return invoke("rename_chapter", { chapterId, title });
}

export async function setChapterTurns(chapterId: string, turnIds: string[]): Promise<void> {
  return invoke("set_chapter_turns", { chapterId, turnIds });
}

export async function deleteChapter(chapterId: string): Promise<void> {
  return invoke("delete_chapter", { chapterId });
}

export async function chapterLines(chapterId: string): Promise<ChapterLineDto[]> {
  return invoke<ChapterLineDto[]>("chapter_lines", { chapterId });
}

/** 一个角色在这些章节里参与过的话；`chapterIds` 为空 = 所有章。 */
export async function characterChapterLines(
  sessionId: string,
  characterId: string,
  chapterIds: string[] = [],
): Promise<ChapterLineDto[]> {
  return invoke<ChapterLineDto[]>("character_chapter_lines", { sessionId, characterId, chapterIds });
}

/** AI 预填摘要，不保存。 */
export async function draftChapterSummary(chapterId: string): Promise<string> {
  return invoke<string>("draft_chapter_summary", { chapterId });
}

export async function saveChapterSummary(chapterId: string, summary: string): Promise<void> {
  return invoke("save_chapter_summary", { chapterId, summary });
}

/** AI 预填统一写入（上帝视角），每个角色一条，不保存。 */
export async function draftUnifiedMemories(
  chapterId: string,
  characterIds: string[],
  includePrivate: boolean,
): Promise<UnifiedDraftDto[]> {
  return invoke<UnifiedDraftDto[]>("draft_unified_memories", { chapterId, characterIds, includePrivate });
}

export async function saveUnifiedMemories(
  chapterId: string,
  items: { character_id: string; body: string }[],
  includePrivate: boolean,
): Promise<ChapterWriteDto[]> {
  return invoke<ChapterWriteDto[]>("save_unified_memories", { chapterId, items, includePrivate });
}

export interface EachDraftItemDto {
  body: string;
  /** 要更新的旧记忆；空 = 新写一条。 */
  target_memory_id: string | null;
  target_body: string | null;
  cite_turn_ids: string[];
}

export interface EachDraftDto {
  character_id: string;
  name: string | null;
  items: EachDraftItemDto[];
}

/** 分视角预填：每个角色按自己的视角提取，标出要更新的旧记忆。不保存。 */
export async function draftChapterEach(chapterId: string, characterIds: string[]): Promise<EachDraftDto[]> {
  return invoke<EachDraftDto[]>("draft_chapter_each", { chapterId, characterIds });
}

/** 保存确认过的分视角记忆。 */
export async function saveChapterEach(
  chapterId: string,
  items: { character_id: string; body: string; target_memory_id: string | null; cite_turn_ids: string[] }[],
): Promise<ChapterWriteDto[]> {
  return invoke<ChapterWriteDto[]>("save_chapter_each", { chapterId, items });
}

export async function chapterMemorySources(
  sessionId: string,
  characterId?: string | null,
): Promise<ChapterMemorySourceDto[]> {
  return invoke<ChapterMemorySourceDto[]>("chapter_memory_sources", {
    sessionId,
    characterId: characterId ?? null,
  });
}

/** 批量删除统一记忆（软删）；混进非统一记忆整批拒绝。 */
export async function deleteUnifiedMemories(sessionId: string, memoryIds: string[]): Promise<number> {
  return invoke<number>("delete_unified_memories", { sessionId, memoryIds });
}

export async function getWorldBackground(sessionId: string): Promise<string> {
  return invoke<string>("get_world_background", { sessionId });
}

export async function setWorldBackground(sessionId: string, background: string): Promise<void> {
  return invoke("set_world_background", { sessionId, background });
}

/** 世界背景改了：聊天区据此重读。 */
export const WORLD_BACKGROUND_CHANGED = "dio:world-background-changed";

// ─── 队列/后台 ───

export async function getHeartbeat(): Promise<unknown> {
  return invoke("get_heartbeat", {});
}

export async function getDivergenceCounts(): Promise<unknown[]> {
  return invoke("get_divergence_counts", {});
}

/**
 * 冷启动的运行状态（是否还生效、剩几轮、策略）。
 *
 * `cards_dir` 是必需的：后端要从卡片文件读 `enabled` 与 `expiry_policy`。
 * 旧封装只传了 `characterId`，后端会因缺参数直接报错 —— 也就是说这个
 * 函数此前根本调不通。
 */
export async function getColdStartStatus(
  characterId: string,
  cardsDir: string,
): Promise<{
  is_active: boolean;
  rounds_remaining: number | null;
  policy: string;
}> {
  return invoke("get_cold_start_status", { characterId, cardsDir });
}

/**
 * 手动退役冷启动。
 *
 * 这是**状态机事件**，不是字段编辑：它把 `character_states` 里的
 * `cold_start_active` 置 false。与「改开场设定」是两件事 —— 改散文不会
 * 让开场立刻失效，退役也不会删掉作者写的那三问。
 */
export async function retireColdStart(characterId: string): Promise<void> {
  return invoke<void>("retire_cold_start", { characterId });
}

// ─── 运行状态全量（角色状态 tab 的数据面）────────────────────────────────

export interface RelationshipViewDto {
  target_id: string;
  /** 卡读不到就报 id，不编名字。 */
  target_name: string | null;
  summary: string;
}

/**
 * 追随 / 寄宿 / 现身与两个「可自行」开关（角色状态页的随身关系）。
 *
 * 读的是主人视角：库里这一行全部给出。对局里只有当事双方读得到（后端
 * `StateReadPolicy::PartiesOnly`），这里不是对局里的任何一方。
 */
export interface CompanionDto {
  /** 追随谁（角色 / 玩家 id）；不追随为 null。 */
  follow: string | null;
  /** 寄宿在谁身上；不寄宿为 null。 */
  reside: string | null;
  /** 寄宿时是否现身；不寄宿时恒为 false。 */
  manifested: boolean;
  /** 可自行离开（自己结束追随；寄宿只由主人解除）。 */
  may_leave: boolean;
  /** 可自行现身 / 隐去。 */
  may_manifest: boolean;
}

/** 角色状态页随身关系的动作，与 Tauri `update_character_companion` 的 `action` 同名。 */
export type CompanionAction =
  | "follow"
  | "unfollow"
  | "reside"
  | "unreside"
  | "manifest"
  | "hide"
  | "allow_leave"
  | "allow_manifest";

export interface RuntimeStateDto {
  health: string;
  companion: CompanionDto;
  realm: string;
  zone: string;
  scene: string;
  detail: string;
  emotional_state: string | null;
  relationships: RelationshipViewDto[];
  /** 性格/原则/目标/定位的**当前运行值** —— 状态模型的领地，分歧计数盯着它与卡的差。 */
  interior: {
    personality: string[];
    principles: string[];
    long_term_goals: string[];
    role_anchors: string[];
  };
  cold_start: {
    is_active: boolean;
    rounds_remaining: number | null;
    policy: string;
  } | null;
}

/**
 * 一个角色在某个世界里的全部运行状态。
 *
 * 之前界面只有健康与位置 —— 不是运行时只有这两样，而是没有命令把其余的
 * 读出来。这条是补上的那扇门。
 */
export async function getCharacterRuntimeState(
  sessionId: string,
  characterId: string,
): Promise<RuntimeStateDto> {
  return invoke<RuntimeStateDto>("get_character_runtime_state", { sessionId, characterId });
}

/**
 * 手动改情绪状态。情绪平时归角色自己写（用他自己的话）；这是主人的改道，
 * 同样被 StateLlm 任务闸挡住。空串 = 清掉（「还没有说过」）。
 */
export async function updateCharacterEmotionalState(
  characterId: string,
  emotionalState: string,
): Promise<void> {
  return invoke<void>("update_character_emotional_state", { characterId, emotionalState });
}

/** 改/加一条关系（upsert）。目标必须在本世界名册里，不能是自己。 */
export async function updateCharacterRelationship(
  characterId: string,
  targetId: string,
  summary: string,
): Promise<void> {
  return invoke<void>("update_character_relationship", { characterId, targetId, summary });
}

/** 删掉一条关系 —— 删的是「这条感觉不存在了」。 */
export async function deleteCharacterRelationship(
  characterId: string,
  targetId: string,
): Promise<void> {
  return invoke<void>("delete_character_relationship", { characterId, targetId });
}

/**
 * 手动改内在当前值（性格/原则/目标/定位，各字段「; 」分隔）。
 *
 * 语义：改这里 = 认定他现在就是这样 —— 卡不动，漂移即刻成立（分歧计数会
 * 显示它）。要连卡一起改、重定基线，走「角色卡」tab 的字段编辑。
 */
export async function updateCharacterInterior(
  characterId: string,
  interior: { personality: string; principles: string; long_term_goals: string; role_anchors: string },
): Promise<void> {
  return invoke<void>("update_character_interior", { characterId, ...interior });
}

/**
 * 把一张整库角色卡**导入当前世界**（加进这一局的名册）。
 *
 * 写了卡 ≠ 登场：登场要显式导入。导入才会建 character_states 行 ——
 * 从那一刻起他才有这个世界的健康/位置/情绪/关系。
 */
export async function addCharacterToSession(
  cardsDir: string,
  characterId: string,
): Promise<string> {
  return invoke<string>("add_character_to_session", { cardsDir, characterId });
}

// ─── 收件箱 ───

export async function getActionInbox(): Promise<{ items: ActionItem[]; total_open: number }> {
  return invoke("get_action_inbox", {});
}

export async function resolveAction(actionId: string, actionDefId: string): Promise<void> {
  return invoke<void>("resolve_action", { actionId, actionDefId });
}

// ─── 文件对话框 ───

export async function saveFileDialog(): Promise<string | null> {
  return invoke<string | null>("save_file_dialog", {});
}

export async function openFileDialog(): Promise<string | null> {
  return invoke<string | null>("open_file_dialog", {});
}

// ─── 角色状态 ───

export async function getRoleWorld(characterId: string): Promise<string | null> {
  return invoke<string | null>("get_role_world", { character: characterId });
}

// ─── 批量导出/导入（统一管理页）───

/**
 * 失败回执：稳定码 + 可展示的具体对象。
 *
 * 句子住在前端（`layout/charExchangeText.ts`）；这里只收机器可读的部分，
 * 后端不拼任何面向用户的英文或中文句子。
 */
export interface CharFailure {
  /** 失败码，如 `missing_entry`。 */
  code: string;
  /** 具体对象（条目名 / 文件名 / 版本号）；没有时 null。 */
  detail: string | null;
}

/** 文件夹里一个 .char 包的预览（list_char_packages 的一行）。 */
export interface CharPackageEntry {
  /** 包绝对路径（导入时用它定位文件）。 */
  path: string;
  /** 文件名。 */
  file_name: string;
  /** 文件大小（字节）。 */
  size_bytes: number;
  /** 包内 baseline 卡的名字；读不出 / 无名 → null。 */
  character_name: string | null;
  /** 包携带的版本数；读不出 → null。 */
  versions: number | null;
  /** 读不出时的原因；null = 完整可读。 */
  error: CharFailure | null;
}

/** 批量导入一行回执。 */
export interface CharImportRow {
  path: string;
  ok: boolean;
  character_id: string | null;
  name: string | null;
  versions: number | null;
  /** 结果说明码：`clean` / `same_name` / `package_id_ignored` /
   *  `same_name_and_package_id`；null = 失败。文案在前端拼。 */
  note: string | null;
  /** 失败原因；null = 成功。 */
  error: CharFailure | null;
}

/** 批量导出一行回执。 */
export interface CharExportRow {
  character_id: string;
  name: string;
  ok: boolean;
  path: string | null;
  versions: number | null;
  /** 失败原因；null = 成功。 */
  error: CharFailure | null;
}

/** 弹文件夹选择器（导入选源目录 / 导出选目标目录），取消 → null。 */
export async function openCharFolderDialog(): Promise<string | null> {
  return invoke<string | null>("open_char_folder_dialog", {});
}

/** 列一个文件夹里所有 .char 包的预览（导入页的批量清单）。 */
export async function listCharPackages(folder: string): Promise<CharPackageEntry[]> {
  return invoke<CharPackageEntry[]>("list_char_packages", { folder });
}

/** 批量导入：逐个串行发号，单文件失败不影响其余，每份回执独立。 */
/** 外部角色卡解析结果：主卡与配角各一份待确认提案（#82 配角分离）。 */
export interface StagedExternalImport {
  proposals: CardProposalDto[];
  /** 解析出来但暂存失败的配角数；0 = 全部落盘。 */
  companions_skipped: number;
}

export async function stageExternalCharacterImport(path: string): Promise<StagedExternalImport> {
  return invoke<StagedExternalImport>("stage_external_character_import", { path });
}

/**
 * #82：用卡模型把一张已暂存的导入提案精修成本地结构化字段。
 *
 * 分段请求、逐段重试；任何一段整体失败时后端不写盘，机械结果原样保留，
 * 提案照旧可以人工确认。`callId` 用于等待弹窗的取消。
 */
export async function refineImportProposal(proposalId: string, callId?: string): Promise<CardProposalDto> {
  return invoke<CardProposalDto>("refine_import_proposal", { proposalId, callId: callId ?? null });
}

export async function importCharacterChars(paths: string[]): Promise<CharImportRow[]> {
  return invoke<CharImportRow[]>("import_character_chars", { paths });
}

/** 批量导出：每个角色一个 .char 写进 outDir，同批重名自动加 id 后缀。 */
/** 导出角色为 PNG：立绘或头像源图内嵌 ccv3 与自家块（源必须是 PNG）。 */
export async function exportCharacterPng(
  characterId: string,
  kind: "portrait" | "avatar",
  outDir: string,
): Promise<string> {
  return invoke<string>("export_character_png", { characterId, kind, outDir });
}

export async function exportCharacterChars(
  characterIds: string[],
  outDir: string,
): Promise<CharExportRow[]> {
  return invoke<CharExportRow[]>("export_character_chars", {
    characterIds,
    outDir,
  });
}

// ─── slash 命令元数据 ───

export interface SlashCommandMeta {
  /** 完整命令字面，如 `/move`。 */
  command: string;
  /** 一句话说明。 */
  summary: string;
  /** 用法模板，含参数占位。 */
  usage: string;
  /** 所属模块的段名（对话、角色、羁绊、地图、设定集）。 */
  group: string;
  /** 参数位，按顺序。 */
  args: SlashArgMeta[];
}

/** slash 命令的一个参数位（后端 `slash::ArgSpec`）。 */
export interface SlashArgMeta {
  /** 显示名，如「角色」。 */
  name: string;
  kind: "character" | "player" | "location" | "health" | "map_change" | "choice" | "text";
  optional: boolean;
  /** choice / health 的选项。 */
  choices: string[];
  /** 吃掉余下整行（台词、改写内容）。 */
  rest: boolean;
}

export async function listSlashCommands(): Promise<SlashCommandMeta[]> {
  return invoke("list_slash_commands", {});
}

// ─── 类型补充 ───

export interface ActionItem {
  id: string;
  kind: string;
  title: string;
  target_character: string | null;
  age_ms: number;
  anchor: { type: string; id: string } | null;
  actions: { id: string; label: string }[];
}

// Re-export types consumers may need
export type { BgJobOutcomeDto } from "../types/BgJobOutcomeDto";

// ─── 自动车卡生成（提案暂存 + 审批） ───

/**
 * 一条待审批的车卡提案（后端 `CardProposal`，snake_case 序列化）。
 *
 * 阶段 1 纯文本：`raw` / `portrait_crop` / `avatar_crop` 都是 null。
 * `card` 是卡体 —— 与 CharacterCardData 同形但没有 character_id（批准时才发号）。
 */
export interface CardProposalDto {
  proposal_id: string;
  session_id: string | null;
  /**
   * 草稿还是成品。
   *
   * 草稿：只有意图与参数，`card` 为空 —— 还没生成。成品：`card` 有内容，等着
   * 保存或拒绝。旧数据没有这个字段，后端按 `generated` 读。
   */
  status?: "draft" | "generated";
  caller: "user" | "chat" | "director";
  importance: "one_shot" | "minor" | "major" | "protagonist";
  intent: string;
  /**
   * 提议者给的名字 / 物种提示。可以没有；用户在草稿上也能改。
   *
   * 它们是**给模型的提示**，不是卡上的字段 —— 卡上的名字在 `card.core.name`。
   */
  name_hint?: string | null;
  species_hint?: string | null;
  created_at: number;
  source_turn_ids: string[];
  card: Omit<CharacterCardData, "character_id">;
  /**
   * 提案者提交时所在的位置：导入时新角色就出现在这里。
   *
   * `null` / 缺省 = 不知道。旧提案没有这一项；空串三段同样不是一个地点。
   */
  position?: {
    realm: string;
    zone: string;
    scene: string;
    detail?: string | null;
  } | null;
  portrait_prompt: string | null;
  portrait_crop: unknown;
  avatar_crop: unknown;
  raw: number[] | null;
}

/**
 * 按意图**直接生成**一张角色卡提案 —— 这一下就花钱。
 *
 * 软件用户那条路不走草稿：花钱的决定是他自己做的，没有谁需要批准。生成结果仍在
 * `.pending/`，进角色库靠 `approve_card_proposal`。角色与导演提的请求走
 * `stageCardDraft`（草稿，不花钱），差别就在这里。
 */
export async function requestCardGeneration(
  cardsDir: string,
  intent: string,
  importance: CardProposalDto["importance"],
  nameHint?: string,
  speciesHint?: string,
  callId?: string,
): Promise<CardProposalDto> {
  return invoke("request_card_generation", {
    cardsDir,
    intent,
    importance,
    nameHint,
    speciesHint,
    callId: callId ?? null,
  });
}

/**
 * 登记一张**草稿**：只记意图与参数，不调模型、不花钱。
 *
 * 角色提的请求与用户自己起草都走它。真正的生成要等用户在草稿上点「生成」。
 */
export async function stageCardDraft(
  cardsDir: string,
  intent: string,
  importance: CardProposalDto["importance"],
  nameHint?: string,
  speciesHint?: string,
  caller?: "user" | "chat" | "director",
): Promise<CardProposalDto> {
  return invoke("stage_card_draft", { cardsDir, intent, importance, nameHint, speciesHint, caller });
}

/**
 * 把一张草稿变成成品 —— 两阶段里**唯一花钱且不可逆**的动作。
 *
 * 成功后草稿被消耗，返回新提案（id 会变）。失败时草稿原样保留：用户可以改完
 * 意图再点一次。
 */
export async function fillCardDraft(
  cardsDir: string,
  proposalId: string,
  /**
   * 批准之前改过的输入。缺一项就是「这一项不变」——不是清空。
   *
   * 后端会先把它们写回草稿再生成：一次模型失败不该把用户改的那几行一起吞掉。
   */
  edits?: {
    intent?: string;
    importance?: CardProposalDto["importance"];
    nameHint?: string;
    speciesHint?: string;
  },
  callId?: string,
): Promise<CardProposalDto> {
  return invoke("fill_card_draft", { cardsDir, proposalId, ...(edits ?? {}), callId: callId ?? null });
}

/**
 * 用 AI 生成一张**用户卡**：一步落盘，不进提案队列。
 *
 * 与角色卡同一套字段、同一条生成链，区别只有发号（`user_…`）与去向（直接入库）。
 * 用户卡是软件用户自己的：没有第二个人会提，也没有谁需要批准。
 */
export async function generateUserCard(
  cardsDir: string,
  intent: string,
  importance: CardProposalDto["importance"],
  nameHint?: string,
  speciesHint?: string,
  callId?: string,
): Promise<string> {
  return invoke<string>("generate_user_card", {
    cardsDir,
    intent,
    importance,
    nameHint,
    speciesHint,
    callId: callId ?? null,
  });
}

// ─── AI 创建世界（新建世界向导第 1 步） ───

/** 一问一答。答案为空 = 跳过了这一题。 */
export interface WorldPlanQuestionAnswerDto {
  question: string;
  answer: string;
}

/** 一次「AI 创建世界」请求：问卷、已答的追问轮、是否允许追问。 */
export interface WorldPlanRequestDto {
  answers: WorldPlanQuestionAnswerDto[];
  follow_ups: WorldPlanQuestionAnswerDto[][];
  allow_follow_up: boolean;
  /** 追问次数；缺省 2，至少 1，不设上限。 */
  max_follow_up_rounds?: number;
}

/** 方案里的一名角色。`existing_id` 有值 = 复用现有卡，否则是待生成的意图。 */
export interface WorldPlanCharacterDto {
  name: string;
  intent: string;
  species?: string | null;
  importance: CardProposalDto["importance"];
  is_player: boolean;
  existing_id?: string | null;
  /** 出场地点：方案场景树里的一条路径（`界/域/场/处`）。 */
  location?: string | null;
}

export interface WorldPlanChapterDto {
  title: string;
  entries: Array<{ name: string; content: string; keys: string[] }>;
}

/** 整理过的世界方案：上限都已执行，可以直接回填向导草稿。 */
export interface WorldPlanDto {
  world_name: string;
  summary: string;
  characters: WorldPlanCharacterDto[];
  /** 场景节点路径，父节点在前。 */
  scenes: string[];
  lore: WorldPlanChapterDto[];
}

export type WorldPlanOutcomeDto =
  | { kind: "follow_up"; questions: string[] }
  | { kind: "plan"; plan: WorldPlanDto };

/**
 * AI 创建世界：问卷进，一轮追问或一份世界方案出。
 *
 * 走角色卡通道；模型先读角色库与旧世界（只读），再交方案。不写任何存储。
 */
export async function planWorld(
  cardsDir: string,
  request: WorldPlanRequestDto,
): Promise<WorldPlanOutcomeDto> {
  return invoke<WorldPlanOutcomeDto>("plan_world", { cardsDir, request });
}

/**
 * 列待处理的车卡提案（草稿与成品都在）。
 *
 * `sessionId` 是审批面板所在的世界：只返回这一世界的提案，外加没有世界的
 * 那些（在角色管理页直接按「生成角色」时没有对话可占）。不传 = 不按世界过滤。
 */
export async function listCardProposals(
  cardsDir: string,
  sessionId?: string | null,
): Promise<CardProposalDto[]> {
  return invoke<CardProposalDto[]>("list_card_proposals", { cardsDir, sessionId });
}

/**
 * 草稿箱里的卡：拒绝过、但没有销毁的那些。
 *
 * 同一个世界规则：只返回这一世界的卡与没有世界的卡；不传 = 不按世界过滤。
 */
export async function listCardDrafts(
  cardsDir: string,
  sessionId?: string | null,
): Promise<CardProposalDto[]> {
  return invoke<CardProposalDto[]>("list_card_drafts", { cardsDir, sessionId });
}

/** 把一张草稿箱里的卡放回审批。 */
export async function restoreCardDraft(cardsDir: string, draftId: string): Promise<void> {
  return invoke<void>("restore_card_draft", { cardsDir, draftId });
}

/**
 * 读提案的原图 data URL（`get_card_proposal_raw`）。
 *
 * 返回**空字符串**表示这条提案没有原图（纯文本提案）——不是 null。
 * 裁剪器只认原图，派生出来的立绘/头像不是重裁的合法来源。
 */
export async function getCardProposalRaw(cardsDir: string, proposalId: string): Promise<string> {
  return invoke<string>("get_card_proposal_raw", { cardsDir, proposalId });
}

/**
 * 批准提案：发号落盘，返回新角色 id。
 *
 * `portrait` / `avatar` 是烤好的派生图 data URL（没有原图时传 undefined）；
 * `portraitCrop` / `avatarCrop` 是这次采用的取景框（null = 全图 / 不记）。
 */
export async function approveCardProposal(
  cardsDir: string,
  proposalId: string,
  portrait?: string | null,
  avatar?: string | null,
  portraitCrop?: unknown | null,
  avatarCrop?: unknown | null,
  /**
   * 预览里改过的字段，只带改过的：`[{ field, value }]`。
   *
   * 不传 = 按盘上那张卡落盘。传了 = 落盘的是用户看到的那一版 —— 与角色管理页
   * 共用同一个校验器（`set_card_field_value`），两处能改同一个字段，就由同一段
   * 代码判定什么算合法。
   */
  edits?: Array<{ field: string; value: string }>,
): Promise<string> {
  return invoke<string>("approve_card_proposal", {
    cardsDir,
    proposalId,
    portrait,
    avatar,
    portraitCrop,
    avatarCrop,
    edits,
  });
}

/**
 * 拒绝提案：回答「这个人这次不进故事」。
 *
 * 已经生成过的那张卡**不销毁** —— 它被移进 `<cards>/.drafts/`（草稿箱），以后还能用。
 * 「不落盘」不等于「不存在」。
 */
export async function rejectCardProposal(cardsDir: string, proposalId: string): Promise<void> {
  return invoke<void>("reject_card_proposal", { cardsDir, proposalId });
}

/** 批准并加入世界：批准后用新角色重启对话，返回新角色 id。 */
export async function approveAndJoin(
  cardsDir: string,
  proposalId: string,
  portrait?: string | null,
  avatar?: string | null,
  portraitCrop?: unknown | null,
  avatarCrop?: unknown | null,
  edits?: Array<{ field: string; value: string }>,
): Promise<string> {
  return invoke<string>("approve_and_join", {
    cardsDir,
    proposalId,
    portrait,
    avatar,
    portraitCrop,
    avatarCrop,
    edits,
  });
}

// ─── 长调用的取消 ───

/** 后端取消后固定返回的文字（`CALL_CANCELLED`）。 */
export const CALL_CANCELLED = "已取消";

/** 这次失败是不是用户自己按了取消：是就不当错误显示。 */
export function isCancelled(e: unknown): boolean {
  return String(e).includes(CALL_CANCELLED);
}

/** 一次长调用的 id：传给命令，按「取消」时再交给 `cancelLlmCall`。 */
export function newCallId(): string {
  return `call-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

/**
 * 取消一次进行中的模型调用。
 *
 * 请求本身在后端仍会跑完（阻塞 HTTP 无法中途掐断），但结果作废、不落盘；
 * 前端应在调用这里的同时立刻停止等待。
 */
export async function cancelLlmCall(callId: string): Promise<void> {
  await invoke("cancel_llm_call", { callId });
}
