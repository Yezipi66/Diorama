export interface BgJobOutcomeDto {
    job_id: string;
    kind: string;
    status: 'pending' | 'running' | 'done' | 'trouble';
    retry_count: number;
    next_retry_at: string | null;
    error_redacted: string | null;
}
