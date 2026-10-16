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
export interface ChatOutputEvent {
    text: string;
    character_name: string | null;
    turn_id: string | null;
    /** 说话角色 id（char_xxx）；用户发言为 null。 */
    speaker_id: string | null;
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
