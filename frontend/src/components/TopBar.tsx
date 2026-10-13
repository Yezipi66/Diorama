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
    <header className="flex items-center justify-between px-4 py-2 border-b border-[var(--border)] bg-[var(--bg-card)]">
      <div className="flex items-center gap-3">
        <span className="text-lg font-bold text-[var(--accent)]">Diorama</span>
        {sessionName && (
          <>
            <span className="text-[var(--fg-muted)]">|</span>
            <span className="font-medium">{sessionName}</span>
          </>
        )}
      </div>
      <div className="flex gap-2 items-center">
        <SessionSwitcher currentSessionId={sessionName} onSwitchSession={onSwitchSession} sessions={sessions} loading={sessionsLoading} />
        {chatStarted && (
          <button
            onClick={onStop}
            className="px-3 py-1 rounded bg-[var(--error)]/20 hover:bg-[var(--error)]/30 text-[var(--error)] text-sm transition-colors"
          >
            ■ 停止
          </button>
        )}
        <button
          onClick={onNewStory}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          + 新建故事
        </button>
        <button
          onClick={onOpenWorld}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          世界设定
        </button>
        <button
          onClick={onOpenCharacters}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          角色
        </button>
        <button
          onClick={onOpenSettings}
          className="px-3 py-1 rounded bg-[var(--bg-hover)] hover:bg-[var(--border)] text-sm transition-colors"
        >
          设置
        </button>
      </div>
    </header>
  );
}
