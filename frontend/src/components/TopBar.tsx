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
    <header className="h-11 flex items-center justify-between px-4 border-b border-[var(--edge-hairline)] shrink-0">
      {/* 左侧：会话名 */}
      <div className="flex items-center gap-2 min-w-0">
        {sessionName && (
          <span className="text-sm font-medium truncate max-w-[200px]">{sessionName}</span>
        )}
        <button
          onClick={onOpenCharacters}
          className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-strong)] text-xs transition-colors shrink-0 cursor-pointer"
        >
          角色
        </button>
      </div>

      {/* 右侧：世界设定 + 设置 + 停止 */}
      <div className="flex items-center gap-1.5 shrink-0">
        <SessionSwitcher currentSessionId={sessionName} onSwitchSession={onSwitchSession} sessions={sessions} loading={sessionsLoading} />
        <button
          onClick={onNewStory}
          className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-strong)] text-xs transition-colors cursor-pointer"
        >
          + 故事
        </button>
        <button
          onClick={onOpenWorld}
          className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-strong)] text-xs transition-colors cursor-pointer"
        >
          世界
        </button>
        <button
          onClick={onOpenSettings}
          className="px-2 py-0.5 rounded bg-[var(--bg-overlay)] hover:bg-[var(--edge-strong)] text-xs transition-colors cursor-pointer"
        >
          设置
        </button>
        {chatStarted && (
          <button
            onClick={onStop}
            className="px-2 py-0.5 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-xs transition-colors cursor-pointer"
          >
            ■ 停止
          </button>
        )}
      </div>
    </header>
  );
}
