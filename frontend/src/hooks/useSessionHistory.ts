import { useState, useCallback } from "react";
import { getSessionHistory } from "../api";
import type { Message } from "../types/Message";

export interface SessionSummary {
  session_id: string;
  turn_count: number;
  last_active: string | null;
}

/**
 * Load a session's history when the user switches sessions.
 *
 * The switcher calls this when the user picks a different session, so the
 * chat area shows what was last said rather than an empty box.
 */
export function useSessionHistory(sessions: SessionSummary[]) {
  const [historyLoading, setHistoryLoading] = useState(false);
  const [messages, setMessages] = useState<Message[]>([]);
  const [error, setError] = useState<string | null>(null);

  const handleSwitchSession = useCallback(async (sessionId: string) => {
    setMessages([]);
    setError(null);
    setHistoryLoading(true);
    try {
      const history = await getSessionHistory(sessionId);
      setMessages(history);
    } catch (e) {
      setError(`加载历史失败：${String(e)}`);
      setMessages([]);
    } finally {
      setHistoryLoading(false);
    }
  }, []);

  const clearNotice = useCallback(() => {
    const target = sessions.find((s) => s.session_id === "");
    if (target && target.turn_count === 0) {
      return "空会话，发送消息后激活";
    }
    return null;
  }, [sessions]);

  return { messages, historyLoading, handleSwitchSession, clearNotice, error };
}
