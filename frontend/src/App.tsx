import { useCallback, useEffect, useState } from "react";
import "./index.css";
import { Toaster } from "./components/ui/sonner";
import { NarrativeStream } from "./narrative/NarrativeStream";
import { StartChatDialog } from "./narrative/StartChatDialog";
import { getChatStatus, type ChatStatusDto } from "./api";
import { useTauriEvent } from "./hooks/useTauriEvent";

/**
 * 应用入口。
 *
 * 会话 id 来自后端的 get_chat_status —— 不是猜 list_sessions 的第一个。
 * 界面显示的历史和发送进入的会话必须是同一个。
 * 名册也从它来：思考点要显示名字，而名字不能从消息回溯（开局第一个
 * 发言者还没说过话）。
 *
 * 除了开局时问一次，还**订阅** `chat-status`：`--new` 的会话 id 是子进程
 * 起的，横幅行什么时候到全看它。只问一次就会错过那个瞬间，从此以为没有
 * 会话 —— 那正是「对话已开始」但顶栏仍显示「未开局」的原因。
 *
 * 顶栏是这一轮加的：没有它就没有任何办法开一个对话（start_chat 前端零调用），
 * 「有内容的叙事流」在真机上无法发生。左栏、右栏、设置页仍留待后续切片。
 */
export default function App() {
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [running, setRunning] = useState<boolean | null>(null);
  const [roster, setRoster] = useState<Record<string, string>>({});

  const applyStatus = useCallback((status: ChatStatusDto) => {
    setRunning(status.running);
    setSessionId(status.session_id);
    const map: Record<string, string> = {};
    for (const entry of status.roster ?? []) {
      map[entry.character_id] = entry.name;
    }
    setRoster(map);
  }, []);

  const refresh = useCallback(() => {
    void getChatStatus()
      .then(applyStatus)
      .catch(() => {
        // 状态查不到时按「没在跑」处理：输入框禁用并说明原因，
        // 而不是让用户以为消息发出去了。
        setRunning(false);
        setSessionId(null);
      });
  }, [applyStatus]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // 后端主动推送：子进程报出会话 id（开局）、停止对话。
  useTauriEvent<ChatStatusDto>("chat-status", applyStatus);

  return (
    <div className="h-full flex flex-col bg-background text-foreground">
      <header className="flex items-center justify-between border-b px-6 py-2.5">
        <div className="flex items-baseline gap-2">
          <span className="font-serif text-sm font-semibold">Diorama</span>
          {running && sessionId ? (
            <span className="text-[11px] text-muted-foreground">{sessionId}</span>
          ) : (
            <span className="text-[11px] text-muted-foreground">未开局</span>
          )}
        </div>
        <StartChatDialog onStarted={refresh} />
      </header>

      <NarrativeStream
        sessionId={sessionId}
        running={running}
        roster={roster}
        onSessionLost={refresh}
      />
      <Toaster />
    </div>
  );
}
