import { useState } from 'react';
import { useTauriEvent } from '../hooks/useTauriEvent';
import type { ToolCallEvent, ToolCallMeta } from '../types/TauriEvents';

const HISTORY_LIMIT = 20;

function ToolCallCard({ call }: { call: ToolCallMeta }) {
  const [expanded, setExpanded] = useState(false);
  const args = typeof call.arguments === 'string' ? call.arguments : JSON.stringify(call.arguments, null, 2);

  return (
    <div className="rounded bg-[var(--bg-raised)] border border-[var(--edge-border)]">
      <button
        onClick={() => setExpanded(!expanded)}
        className="w-full flex items-center gap-2 px-2 py-1.5 text-left hover:bg-[var(--bg-overlay)] transition-colors"
      >
        <span className={`w-2 h-2 rounded-full flex-shrink-0 ${call.success ? 'bg-[var(--success)]' : 'bg-[var(--error)]'}`} />
        <span className="text-xs font-mono text-[var(--accent)] truncate">{call.name}</span>
        <span className="text-[10px] text-[var(--fg-muted)] ml-auto">
          {call.success ? '✓' : '✗'}
        </span>
        <span className="text-[10px] text-[var(--fg-muted)]">
          {expanded ? '▼' : '▶'}
        </span>
      </button>
      {expanded && (
        <div className="px-2 pb-2 space-y-1">
          <div className="text-[10px] text-[var(--fg-muted)]">
            <div className="font-semibold mb-0.5">Arguments</div>
            <pre className="whitespace-pre-wrap break-words font-mono">{args}</pre>
          </div>
          <div className="text-[10px] text-[var(--fg-muted)]">
            <div className="font-semibold mb-0.5">Result</div>
            <pre className="whitespace-pre-wrap break-words font-mono">{call.result || '(empty)'}</pre>
          </div>
        </div>
      )}
    </div>
  );
}

export function ToolCallPanel() {
  const [currentCalls, setCurrentCalls] = useState<ToolCallMeta[]>([]);
  const [history, setHistory] = useState<ToolCallMeta[]>([]);

  useTauriEvent<ToolCallEvent>('tool-call', (event) => {
    setCurrentCalls(event.calls);
    setHistory((prev) => {
      const next = [...prev, ...event.calls];
      return next.slice(-HISTORY_LIMIT);
    });
  });

  return (
    <div className="border-t border-[var(--edge-border)] bg-[var(--bg-canvas)]">
      {/* Current calls */}
      {currentCalls.length > 0 && (
        <div className="border-b border-[var(--edge-border)]">
          <div className="px-3 py-1.5 text-[10px] font-semibold text-[var(--fg-muted)] uppercase tracking-wider">
            当前执行 ({currentCalls.length})
          </div>
          <div className="px-3 pb-2 space-y-1">
            {currentCalls.map((call, i) => (
              <ToolCallCard key={`current-${i}`} call={call} />
            ))}
          </div>
        </div>
      )}
      {/* History */}
      {history.length > 0 && (
        <div>
          <details className="group">
            <summary className="px-3 py-1.5 text-[10px] font-semibold text-[var(--fg-muted)] uppercase tracking-wider cursor-pointer hover:bg-[var(--bg-overlay)] transition-colors list-none">
              <span className="group-open:rotate-90 inline-block mr-1 transition-transform">▶</span>
              历史 ({history.length})
            </summary>
            <div className="px-3 pb-2 space-y-1">
              {history.map((call, i) => (
                <ToolCallCard key={`history-${i}`} call={call} />
              ))}
            </div>
          </details>
        </div>
      )}
      {/* Empty state */}
      {currentCalls.length === 0 && history.length === 0 && (
        <div className="px-3 py-2 text-xs text-[var(--fg-muted)] text-center">
          暂无工具调用
        </div>
      )}
    </div>
  );
}
