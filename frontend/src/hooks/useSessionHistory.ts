import { useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";

export interface HistoryMessage {
  id: string;
  turn_id?: string;
  role: "user" | "character";
  text: string;
  characterName?: string;
  timestamp: number;
}

export interface SessionSummary {
  session_id: string;
  turn_count: number;
  last_active: string | null;
}

/**
 * ⭐ Load a session's history when the user switches sessions.
 *
 * The switcher calls this when the user picks a different session, so the
 * chat area shows what was last said rather than an empty box. Returns the
 * history messages, a loading flag, and the switch function itself.
 */
export function useSessionHistory(sessions: SessionSummary[]) {
  const [historyLoading, setHistoryLoading] = useState(false);
  const [messages, setMessages] = useState<HistoryMessage[]>([]);

  const handleSwitchSession = useCallback(
    async (sessionId: string) => {
      setMessages([]);
      setHistoryLoading(true);
      try {
        const history = await invoke<
          { text: string; character_name: string | null; turn_id: string | null }[]
        >("get_session_history", { sessionId, limit: 50 });
        const msgs: HistoryMessage[] = history.map((h, i) => ({
          id: `hist_${i}_${h.turn_id ?? ""}`,
          turn_id: h.turn_id ?? undefined,
          role: (h.character_name ? "character" : "user") as "character" | "user",
          text: h.text,
          characterName: h.character_name ?? undefined,
          timestamp: Date.now(),
        }));
        setMessages(msgs);
      } catch (e) {
        console.error("Failed to load session history:", e);
        setMessages([]);
      } finally {
        setHistoryLoading(false);
      }
    },
    []
  );

  const clearNotice = useCallback(() => {
    const target = sessions.find((s) => s.session_id === "");
    if (target && target.turn_count === 0) {
      return "空会话，发送消息后激活";
    }
    return null;
  }, [sessions]);

  return { messages, historyLoading, handleSwitchSession, clearNotice };
}
