import { useEffect, useState } from "react";
import "./index.css";
import { Toaster } from "./components/ui/sonner";
import { NarrativeStream } from "./narrative/NarrativeStream";
import { getChatStatus } from "./api";

/**
 * 应用入口。当前只装配中间叙事流这一个切片。
 *
 * 左栏、右栏、顶栏、设置页在后续切片里加。
 * 事件订阅在 NarrativeStream 里，不在这一层。
 *
 * 会话 id 来自后端的 get_chat_status —— 不是猜 list_sessions 的第一个。
 * 界面显示的历史和发送进入的会话必须是同一个。
 * 名册也从它来：思考点要显示名字，而名字不能从消息回溯（开局第一个
 * 发言者还没说过话）。
 */
export default function App() {
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [running, setRunning] = useState<boolean | null>(null);
  const [roster, setRoster] = useState<Record<string, string>>({});

  useEffect(() => {
    void getChatStatus()
      .then((status) => {
        setRunning(status.running);
        setSessionId(status.session_id);
        const map: Record<string, string> = {};
        for (const entry of status.roster ?? []) {
          map[entry.character_id] = entry.name;
        }
        setRoster(map);
      })
      .catch(() => {
        // 状态查不到时按「没在跑」处理：输入框禁用并说明原因，
        // 而不是让用户以为消息发出去了。
        setRunning(false);
        setSessionId(null);
      });
  }, []);

  return (
    <div className="h-full flex flex-col bg-background text-foreground">
      <NarrativeStream sessionId={sessionId} running={running} roster={roster} />
      <Toaster />
    </div>
  );
}
