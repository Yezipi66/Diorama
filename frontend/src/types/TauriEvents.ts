import type { ToolCallMeta } from './ToolCallMeta';
import type { BgJobOutcomeDto } from './BgJobOutcomeDto';

export type { BgJobOutcomeDto, ToolCallMeta };

export interface ToolCallEvent {
    turn_id: string;
    calls: ToolCallMeta[];
}

export interface BgJobOutcomeEvent {
    job_id: string;
    kind: string;
    status: 'pending' | 'running' | 'done' | 'trouble';
    retry_count: number;
    next_retry_at: string | null;
    error_redacted: string | null;
}

// Chat output event payload (mirrors ChatOutput from Rust)
/** 对话 SSE 的增量文本；reset 时清掉临时半句。 */
export interface ChatStreamEvent {
    character_id: string;
    character_name: string;
    text: string;
    reset: boolean;
}

export interface ChatOutputEvent {
    text: string;
    character_name: string | null;
    turn_id: string | null;
    /** 说话角色 id（char_xxx）；用户发言为 null。 */
    speaker_id: string | null;
    /** 这条消息落下时记录的地点；空串 = 当时没人记录位置。 */
    scene: string;
}

// LLM status event payload (mirrors LLMStatus from Rust)
export interface LLMStatusEvent {
    name: string;
    status: string;
    queue_depth: number;
    last_call: string | null;
    error_count: number;
}

// World state event payload (mirrors WorldState from Rust)
export interface WorldStateEvent {
    scene: string;
    chapter: string;
    characters: {
        name: string;
        location: string;
        health: string;
    }[];
}

// Speaker change event payload (mirrors SpeakerChangeEvent from Rust)
//
// `thought` is `None` for every selection the backend currently makes — the
// director decides *who* speaks, never *why*, so there is no text to show.
// It is present so the moment a source exists (a reason the director returns
// alongside the id) the renderer can consume it without a protocol change.
export interface SpeakerChangeEvent {
    character_id: string;
    thought: string | null;
}

/**
 * `speaker-phase` 事件：说话人回答到哪一步（后端 `@phase` 行）。
 *
 * kind：`start` / `recall` / `tool`（detail = 工具名）/ `compose` /
 * `retry`（detail = `n/max 等待毫秒 原因`）/ `error`（detail = 原因）。
 * gender：`female` / `male` / `neutral` / `unspecified`。
 */
export interface SpeakerPhaseEvent {
    character_id: string;
    gender: string;
    kind: string;
    detail: string | null;
}

/**
 * `chat-busy` 事件：模型正在回答这一回合，还是回到了等输入（#47）。
 *
 * 为什么要这个事件、而不是用 `speaker-change` 推：那个是按**角色**设和清
 * 的，一轮里导演让两个角色说话时它会在中间清一次，转圈就会闪。而
 * `chat-output` 也判不出轮末 —— 这一轮可能还有下一个角色要说话。轮次的
 * 忙闲只有后端知道，所以由后端说。
 */
export interface ChatBusyEvent {
    busy: boolean;
}

/**
 * `chat-exit` 事件：`diorama chat` 子进程结束了（mirrors `ChatExit` from Rust）。
 *
 * 退出码和 stderr 尾巴**只在这条事件里存在** —— 之后查 `get_chat_status`
 * 只能得到「没有对话在跑」，问不出「为什么」。所以前端收到它必须当场显示，
 * 否则用户看到的就是界面突然不动了，没有任何线索。
 */
export interface ChatExitEvent {
    /** 退出码；被信号杀死时为 null。 */
    code: number | null;
    /** stderr 的最后几行（最多 20 行）。 */
    stderr_tail: string[];
}

/**
 * `chat-note` 事件：运行时状态行（mirrors `ChatNoteEvent` from Rust）。
 *
 * 后端以 `@note …` 写在 stdout 上（如 `…世界正在变化...`）。它不是任何角色
 * 说的话 —— 早先它不带前缀，前端就把它当上一条回复的续行接进了角色正文里。
 */
export interface ChatNoteEvent {
    text: string;
}

/**
 * `card-proposal` 事件：这一回合被一张角色卡提案占住。
 *
 * 它是状态事件，不是一条消息；叙事流据此暂停输入并提供查看入口。提案本身
 * 仍以 `.pending/{id}` 为正本，这里只带定位所需的 id 与来源。
 */
export interface CardProposalEvent {
    id: string;
    caller: 'chat' | 'director' | 'user';
}
