import { useEffect, useState } from "react";
import "./index.css";
import { Toaster } from "./components/ui/sonner";
import { NarrativeStream } from "./narrative/NarrativeStream";
import { listSessions } from "./api";

/**
 * 应用入口。当前只装配中间叙事流这一个切片。
 *
 * 左栏、右栏、顶栏、设置页在后续切片里加。
 * 事件订阅在 NarrativeStream 里，不在这一层。
 */
export default function App() {
  const [sessionId, setSessionId] = useState<string | null>(null);

  useEffect(() => {
    void listSessions()
      .then((sessions) => {
        const list = sessions as { session_id: string }[];
        if (list.length > 0) setSessionId(list[0].session_id);
      })
      .catch(() => {
        /* 没有会话不是错误：输入框会以 send 失败为准切禁用 */
      });
  }, []);

  return (
    <div className="h-full flex flex-col bg-background text-foreground">
      <NarrativeStream sessionId={sessionId} />
      <Toaster />
    </div>
  );
}
