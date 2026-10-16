import { useEffect } from "react";
import "./index.css";
import { useTauriEvent } from "./hooks/useTauriEvent";
import type { ChatOutputEvent, LLMStatusEvent, SpeakerChangeEvent, WorldStateEvent } from "./types/TauriEvents";

/**
 * 应用入口空壳。
 *
 * 旧组件已全部删除，新的 shadcn/ui 界面切片将在后续提交中逐步添加。
 * 当前只保留挂载和事件订阅，确保应用能启动、能接收 Tauri 事件。
 */
export default function App() {
  useTauriEvent<ChatOutputEvent>("chat-output", () => {});
  useTauriEvent<LLMStatusEvent>("llm-status", () => {});
  useTauriEvent<SpeakerChangeEvent>("speaker-change", () => {});
  useTauriEvent<WorldStateEvent>("world-state", () => {});

  useEffect(() => {
    // 应用挂载后的初始化逻辑在后续切片中实现
  }, []);

  return (
    <div className="h-full flex flex-col bg-background text-foreground">
      {/* 新的 shadcn/ui 界面切片将在后续提交中填充 */}
    </div>
  );
}
