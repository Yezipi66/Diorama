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
