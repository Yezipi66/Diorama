import { useState } from "react";

export interface SessionSummary {
  session_id: string;
  turn_count: number;
  last_active: string | null;
}

interface SessionSwitcherProps {
  currentSessionId?: string;
  onSwitchSession?: (sessionId: string) => void;
  sessions: SessionSummary[];
  loading: boolean;
}

export function SessionSwitcher({ currentSessionId, onSwitchSession, sessions, loading }: SessionSwitcherProps) {
  const [showDropdown, setShowDropdown] = useState(false);

  const handleSelect = (sessionId: string) => {
    setShowDropdown(false);
    if (onSwitchSession && sessionId !== currentSessionId) {
      onSwitchSession(sessionId);
    }
  };

  if (loading) {
    return (
      <span className="text-xs text-[var(--fg-muted)]">加载会话...</span>
    );
  }

  if (sessions.length <= 1) {
    return null;
  }

  const currentSession = sessions.find((s) => s.session_id === currentSessionId);
  const displayLabel = currentSession
    ? currentSession.session_id
    : "选择会话";

  return (
    <div className="relative">
      <button
        onClick={() => setShowDropdown(!showDropdown)}
        className="px-3 py-1 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-strong)] text-sm transition-colors flex items-center gap-1 cursor-pointer"
        title="切换会话"
      >
        <span className="max-w-[120px] truncate">{displayLabel}</span>
        <span className="text-[10px]">{showDropdown ? "▲" : "▼"}</span>
      </button>
      {showDropdown && (
        <div className="absolute top-full left-0 mt-1 bg-[var(--bg-raised)] border border-[var(--edge-border)] rounded-lg shadow-lg overflow-hidden z-50 min-w-[200px]">
          {sessions.map((s) => (
            <div
              key={s.session_id}
              className={`px-3 py-2 cursor-pointer hover:bg-[var(--bg-overlay)] transition-colors ${
                s.session_id === currentSessionId ? "bg-[var(--bg-overlay)]" : ""
              }`}
              onClick={() => handleSelect(s.session_id)}
            >
              <div className="flex items-center justify-between">
                <span className="text-sm truncate max-w-[140px]">{s.session_id}</span>
                {s.turn_count === 0 && (
                  <span className="text-[10px] text-[var(--fg-muted)] ml-2">空</span>
                )}
              </div>
              <div className="text-[10px] text-[var(--fg-muted)]">
                {s.turn_count > 0 ? `${s.turn_count} 轮` : "空会话"}
                {s.last_active && ` · ${s.last_active}`}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
