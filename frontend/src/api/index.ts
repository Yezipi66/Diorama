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
import type { CharacterCardData } from "../character/types";
import type { Message } from "../types/Message";
import type { ToolCallMeta } from "../types/ToolCallMeta";
import type { MemoryDto } from "../types/MemoryDto";
import type { RetrievalAttributionDto } from "../types/RetrievalAttributionDto";

// ─── 角色卡 ───

export async function getCharacterCard(characterId: string): Promise<CharacterCardData> {
  return invoke<CharacterCardData>("get_character_card", { characterId });
}

export async function editCardField(
  characterId: string,
  field: string,
  value: string,
): Promise<{ version: number; warnings: { field: string; message: string }[] }> {
  return invoke("edit_card_field", { characterId, field, value });
}

export async function getCardHistory(characterId: string): Promise<unknown[]> {
  return invoke("get_card_history", { characterId });
}

export async function compareCardVersions(
  characterId: string,
  v1: number,
  v2: number,
): Promise<unknown[]> {
  return invoke("compare_card_versions", { characterId, v1, v2 });
}

export async function rollbackCardVersion(
  characterId: string,
  version: number,
): Promise<void> {
  return invoke<void>("rollback_card_version", { characterId, version });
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

export async function readCardImage(path: string): Promise<string | null> {
  return invoke<string | null>("read_card_image", { path });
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

export async function updateCharacterPosition(
  characterId: string,
  realm: string,
  zone: string,
  scene: string,
  detail: string,
): Promise<void> {
  return invoke<void>("update_character_position", { characterId, realm, zone, scene, detail });
}

export async function updateCharacterHealth(
  characterId: string,
  health: string,
): Promise<void> {
  return invoke<void>("update_character_health", { characterId, health });
}

// ─── 会话 ───

export async function listSessions(): Promise<unknown[]> {
  return invoke("list_sessions", {});
}

export async function sendMessage(message: string): Promise<string> {
  return invoke<string>("send_message", { message });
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
  character_name: string | null;
  turn_id: string | null;
  speaker_id: string | null;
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
 * 真实 store 里存在这类历史行（`~/.diorama/memory.db` 的 turns 表里有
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
    timestamp: 0,
  };
}

export async function getSessionHistory(sessionId: string): Promise<Message[]> {
  const rows = await invoke<ChatOutputDto[]>("get_session_history", { sessionId });
  return (rows ?? [])
    .map(chatOutputToMessage)
    .filter((m): m is Message => m !== null);
}

export async function getChatStatus(): Promise<ChatStatusDto> {
  return invoke<ChatStatusDto>("get_chat_status", {});
}

// ─── 开局 ───

/** 后端 `get_startup_info` 的返回：开局前可用的路径与角色。 */
export interface StartupInfoDto {
  cards_dir: string;
  store: string;
  /** 可选的玩家角色（`user_` 前缀）。 */
  user_cards: CharacterSummaryDto[];
  /** 可选的角色。 */
  characters: CharacterSummaryDto[];
}

/**
 * 开局前能问的东西。与 `list_characters` 的区别：后者要求 config 已存在
 * （只有 start_chat 会设），开局前调用会报「No active chat session」。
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
}

export async function startChat(params: StartChatParams): Promise<string> {
  return invoke<string>("start_chat", { config: params });
}

// ─── 世界 ───

export async function getWorldState(): Promise<unknown> {
  return invoke("get_world_state", {});
}

export async function getSceneTree(): Promise<unknown> {
  return invoke("get_scene_tree", {});
}

export async function getStoryRuler(): Promise<unknown> {
  return invoke("get_story_ruler", {});
}

export async function getWorldLorebook(): Promise<unknown> {
  return invoke("get_world_lorebook", {});
}

export async function setWorldLorebook(params: {
  canon: string;
  rules: string | null;
  reason: string;
}): Promise<number> {
  return invoke<number>("set_world_lorebook", params);
}

export async function revertWorldLorebook(
  to: number,
  reason: string,
): Promise<number> {
  return invoke<number>("revert_world_lorebook", { to, reason });
}

export async function armWorldReplay(): Promise<void> {
  return invoke<void>("arm_world_replay", {});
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

// ─── 设置 ───

export async function getSettings(): Promise<Record<string, unknown>> {
  return invoke("get_settings", {});
}

export interface PromptIssue {
  /** `high`：提示词会静默地不再做它的事；`medium`：值得看，但不会静默出错。 */
  severity: "high" | "medium";
  message: string;
}

export interface PromptTemplate {
  id: string;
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

export async function getMemories(characterId: string): Promise<MemoryDto[]> {
  return invoke<MemoryDto[]>("get_memories", { characterId });
}

// ─── 队列/后台 ───

export async function getHeartbeat(): Promise<unknown> {
  return invoke("get_heartbeat", {});
}

export async function getDivergenceCounts(): Promise<unknown[]> {
  return invoke("get_divergence_counts", {});
}

export async function getColdStartStatus(characterId: string): Promise<{
  is_active: boolean;
  rounds_remaining: number | null;
  policy: string;
}> {
  return invoke("get_cold_start_status", { characterId });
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
  return invoke<string | null>("get_role_world", { characterId });
}

// ─── 导出/导入 ───

export async function exportCharacterChar(path: string, characterId: string): Promise<void> {
  return invoke<void>("export_character_char", { path, characterId });
}

export async function importCharacterChar(path: string): Promise<{
  message: string;
  name: string;
}> {
  return invoke("import_character_char", { path });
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
