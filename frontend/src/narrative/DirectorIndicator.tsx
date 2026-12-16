import { useState } from "react";
import { useTauriEvent } from "@/hooks/useTauriEvent";
import { laneDotClass } from "@/layout/HeartbeatLanes";
import type { ChatBusyEvent } from "@/types/TauriEvents";

/**
 * 聊天界面里的导演提示：导演 LLM 正在决定下一位发言时，在消息流末尾亮一盏灯。
 *
 * 灯与待处理栏的心跳灯是同一盏（同色、同一个 `animate-breathe` 呼吸），
 * 数据也是同一条 `llm-lane` 事件，只取 `id === "director"`。
 * 处理中呼吸；重试中带上重试次数；其余状态（空闲、成功、搁置）不显示，
 * 搁置的明细仍在待处理栏里。这一回合结束（`chat-busy` 报闲）时一并收起；
 * 角色正在输入时让位给输入提示（组件常驻，只是不画，事件不会漏）。
 */
export function DirectorIndicator({ hidden = false }: { hidden?: boolean }) {
  const [lane, setLane] = useState<{ state: string; detail: string } | null>(null);

  useTauriEvent<{ id: string; state: string; detail?: string }>("llm-lane", (event) => {
    if (event.id !== "director") return;
    setLane({ state: event.state, detail: event.detail ?? "" });
  });
  useTauriEvent<ChatBusyEvent>("chat-busy", (event) => {
    if (!event.busy) setLane(null);
  });

  if (hidden || !lane || (lane.state !== "working" && lane.state !== "retrying")) return null;
  const retrying = lane.state === "retrying";
  return (
    <div
      data-slot="director-indicator"
      role="status"
      className="flex w-full max-w-[680px] items-center gap-2 py-1 text-xs text-muted-foreground"
    >
      <span
        className={`size-[7px] shrink-0 rounded-full ${laneDotClass(retrying ? "working" : lane.state)} ${retrying ? "animate-breathe-fast" : "animate-breathe"}`}
        aria-hidden="true"
      />
      <span>{retrying ? `导演重试中${lane.detail ? ` · ${lane.detail}` : ""}` : "导演正在安排下一位发言"}</span>
    </div>
  );
}
