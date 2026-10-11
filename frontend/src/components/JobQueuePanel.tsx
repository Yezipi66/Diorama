import { useState, useEffect, useCallback, useRef } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useTauriEvent } from '../hooks/useTauriEvent';
import type { BgJobOutcomeEvent, BgJobOutcomeDto } from '../types/TauriEvents';

const HISTORY_LIMIT = 20;

interface QueueStatsSnapshot {
    pending: number;
    running: number;
    failed: number;
    done: number;
}

type JobStatus = 'pending' | 'running' | 'done' | 'trouble';

function StatusDot({ status }: { status: JobStatus }) {
    const color = status === 'done'
        ? 'bg-[var(--success)]'
        : status === 'trouble'
            ? 'bg-[var(--error)]'
            : 'bg-[var(--working)]';
    return <span className={`w-2 h-2 rounded-full flex-shrink-0 ${color}`} />;
}

function JobCard({ job, onRetry }: { job: BgJobOutcomeDto; onRetry: (jobId: string) => void }) {
    const [expanded, setExpanded] = useState(false);
    const canRetry = job.status === 'trouble';

    return (
        <div className="rounded bg-[var(--bg-card)] border border-[var(--border)]">
            <button
                onClick={() => setExpanded(!expanded)}
                className="w-full flex items-center gap-2 px-2 py-1.5 text-left hover:bg-[var(--bg-hover)] transition-colors"
            >
                <StatusDot status={job.status} />
                <span className="text-xs font-mono text-[var(--accent)] truncate">{job.kind}</span>
                <span className="text-[10px] text-[var(--fg-muted)] ml-auto">
                    {job.status === 'done' ? '✓' : '✗'}
                </span>
                <span className="text-[10px] text-[var(--fg-muted)]">
                    {expanded ? '▼' : '▶'}
                </span>
            </button>
            {expanded && (
                <div className="px-2 pb-2 space-y-1">
                    <div className="text-[10px] text-[var(--fg-muted)]">
                        <span className="font-semibold">Job ID:</span> <span className="font-mono">{job.job_id}</span>
                    </div>
                    <div className="text-[10px] text-[var(--fg-muted)]">
                        <span className="font-semibold">Status:</span> {job.status}
                    </div>
                    <div className="text-[10px] text-[var(--fg-muted)]">
                        <span className="font-semibold">Retries:</span> {job.retry_count}
                    </div>
                    {job.next_retry_at && (
                        <div className="text-[10px] text-[var(--fg-muted)]">
                            <span className="font-semibold">Next retry:</span> {job.next_retry_at}
                        </div>
                    )}
                    {job.error_redacted && (
                        <div className="text-[10px] text-[var(--error)]">
                            <span className="font-semibold">Error:</span> {job.error_redacted}
                        </div>
                    )}
                    {canRetry && (
                        <button
                            onClick={(e) => {
                                e.stopPropagation();
                                onRetry(job.job_id);
                            }}
                            className="mt-1 px-2 py-0.5 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-[10px] transition-colors"
                        >
                            ↻ 重试
                        </button>
                    )}
                </div>
            )}
        </div>
    );
}

export function JobQueuePanel() {
    const [stats, setStats] = useState<QueueStatsSnapshot | null>(null);
    const [jobs, setJobs] = useState<BgJobOutcomeDto[]>([]);

    // Fetch initial snapshot (500ms debounce to coalesce rapid Tauri events)
    const refreshTimeoutRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
    const refresh = useCallback(() => {
        if (refreshTimeoutRef.current) clearTimeout(refreshTimeoutRef.current);
        refreshTimeoutRef.current = setTimeout(async () => {
            try {
                const s = await invoke<QueueStatsSnapshot>('get_queue_stats');
                setStats(s);
            } catch {
                // No active chat session yet — keep previous stats
            }
            try {
                const outcomes = await invoke<BgJobOutcomeDto[]>('get_recent_outcomes', { limit: HISTORY_LIMIT });
                setJobs(outcomes.slice(0, HISTORY_LIMIT));
            } catch {
                // No queue file yet — keep previous jobs
            }
        }, 500);
    }, []);

    useEffect(() => {
        refresh();
    }, [refresh]);

    // Live update via Tauri event
    useTauriEvent<BgJobOutcomeEvent>('bg-job-outcome', (event) => {
        setJobs((prev) => {
            const updated = prev.map((j) =>
                j.job_id === event.job_id
                    ? {
                        ...j,
                        status: event.status,
                        retry_count: event.retry_count,
                        next_retry_at: event.next_retry_at,
                        error_redacted: event.error_redacted,
                    }
                    : j
            );
            const exists = updated.some((j) => j.job_id === event.job_id);
            if (!exists) {
                updated.unshift({
                    job_id: event.job_id,
                    kind: event.kind,
                    status: event.status,
                    retry_count: event.retry_count,
                    next_retry_at: event.next_retry_at,
                    error_redacted: event.error_redacted,
                });
            }
            return updated.slice(0, HISTORY_LIMIT);
        });
        // Refresh stats to reflect the new outcome
        refresh();
    });

    const handleRetry = useCallback(async (jobId: string) => {
        try {
            await invoke('retry_job', { jobId });
            await refresh();
        } catch (e) {
            console.error(`Failed to retry job ${jobId}:`, e);
        }
    }, [refresh]);

    if (jobs.length === 0 && !stats) {
        return null;
    }

    return (
        <div className="border-t border-[var(--border)] bg-[var(--bg)]">
            {/* Queue stats summary */}
            {stats && (
                <div className="px-3 py-1.5 flex items-center gap-3 text-[10px] text-[var(--fg-muted)] border-b border-[var(--border)]">
                    <span>pending: {stats.pending}</span>
                    <span>running: {stats.running}</span>
                    <span>failed: {stats.failed}</span>
                    <span>done: {stats.done}</span>
                </div>
            )}
            {/* Job list */}
            {jobs.length > 0 && (
                <div className="px-3 py-1.5 text-[10px] font-semibold text-[var(--fg-muted)] uppercase tracking-wider">
                    最近任务 ({jobs.length})
                </div>
            )}
            <div className="px-3 pb-2 space-y-1">
                {jobs.map((job) => (
                    <JobCard key={job.job_id} job={job} onRetry={handleRetry} />
                ))}
            </div>
            {jobs.length === 0 && (
                <div className="px-3 py-2 text-xs text-[var(--fg-muted)] text-center">
                    暂无后台任务
                </div>
            )}
        </div>
    );
}
