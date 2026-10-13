import { SessionSwitcher, type SessionSummary } from "./SessionSwitcher";

export function TopBar({ sessionName, onNewStory, onOpenSettings, onOpenWorld, onOpenCharacters, onStop, chatStarted, onSwitchSession, sessions, sessionsLoading }: {
  sessionName?: string;
  onNewStory: () => void;
  onOpenSettings: () => void;
  onOpenWorld: () => void;
  onOpenCharacters: () => void;
  onStop: () => void;
  chatStarted: boolean;
  onSwitchSession: (sessionId: string) => void;
  sessions: SessionSummary[];
  sessionsLoading: boolean;
}) {
  return (
    <header className="h-12 flex items-center justify-between px-4 border-b border-[var(--border)] bg-[var(--bg-card)] shrink-0">
      {/* 左侧：场景标题 + 角色 */}
      <div className="flex items-center gap-2 min-w-0">
        <span className="text-sm font-bold text-[var(--accent)] shrink-0">Diorama</span>
        {sessionName && (
          <>
            <span className="text-[var(--fg-muted)] text-xs">|</span>
            <span className="text-sm font-medium truncate max-w-[200px]">{sessionName}</span>
          </>
        )}
        <button
          onClick={onOpenCharacters}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-xs transition-colors shrink-0"
        >
          角色
        </button>
      </div>

      {/* 中间：模式切换占位 */}
      <div className="flex items-center gap-1">
        <span className="text-[10px] text-[var(--fg-muted)] bg-[var(--bg-hover)] px-2 py-0.5 rounded">
          对话模式
        </span>
      </div>

      {/* 右侧：世界设定 + 设置 + 停止 */}
      <div className="flex items-center gap-1.5 shrink-0">
        <SessionSwitcher currentSessionId={sessionName} onSwitchSession={onSwitchSession} sessions={sessions} loading={sessionsLoading} />
        <button
          onClick={onNewStory}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-xs transition-colors"
        >
          + 故事
        </button>
        <button
          onClick={onOpenWorld}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-xs transition-colors"
        >
          世界
        </button>
        <button
          onClick={onOpenSettings}
          className="px-2 py-0.5 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-xs transition-colors"
        >
          设置
        </button>
        {chatStarted && (
          <button
            onClick={onStop}
            className="px-2 py-0.5 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-xs transition-colors"
          >
            ■ 停止
          </button>
        )}
      </div>
    </header>
  );
}
