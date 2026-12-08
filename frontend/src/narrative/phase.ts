import type { SpeakerPhaseEvent } from "../types/TauriEvents";

/**
 * 回答进度的显示文字。
 *
 * 故事里的进度（开场、回想、环顾）用角色的口吻写，从不出现工具名；
 * 重试与失败是运行状态，如实写出原因与重试次数。
 */
export type PhaseTone = "story" | "status" | "error";

export interface PhaseView {
  text: string;
  tone: PhaseTone;
}

/** 开场那句，按卡上的性别分组。 */
const OPENERS: Record<string, string[]> = {
  female: ["{name}轻轻抬起眼…", "{name}微微侧过头…", "{name}抿了抿唇…"],
  male: ["{name}沉默了片刻…", "{name}略一沉吟…", "{name}缓缓抬起眼…"],
  neutral: ["{name}停顿了一下…", "{name}若有所思…", "{name}正要开口…"],
};

/** 工具名到故事里的动作。没列出的工具用 `TOOL_FALLBACK`。 */
const TOOL_PHRASES: Record<string, string> = {
  perceive_nearby: "{name}环顾四周…",
  observe_target: "{name}打量着对方…",
  listen_to: "{name}侧耳细听…",
  get_own_state: "{name}理了理思绪…",
  get_own_card: "{name}理了理思绪…",
  recall_memories: "{name}在回想往事…",
  recall_world_lorebook: "{name}想起世间的旧闻…",
  mark_for_memory: "{name}把此刻默默记下…",
  write_own_memory: "{name}把此刻默默记下…",
  set_own_position: "{name}挪动了位置…",
  reconsider_the_world: "{name}重新打量周遭…",
};
const TOOL_FALLBACK = "{name}留意着周遭…";
const RECALL = "{name}在回想往事…";
const COMPOSE = "{name}正要开口…";

function fill(pattern: string, name: string): string {
  return pattern.split("{name}").join(name);
}

/** 开场句的挑选：`pick` 给 [0,1) 的数，测试里传定值。 */
export function phaseView(
  event: SpeakerPhaseEvent,
  name: string,
  pick: () => number = Math.random,
): PhaseView | null {
  const detail = event.detail ?? "";
  switch (event.kind) {
    case "start": {
      const pool = OPENERS[event.gender] ?? OPENERS.neutral;
      const index = Math.min(pool.length - 1, Math.floor(pick() * pool.length));
      return { text: fill(pool[index], name), tone: "story" };
    }
    case "recall":
      return { text: fill(RECALL, name), tone: "story" };
    case "tool":
      return { text: fill(TOOL_PHRASES[detail.trim()] ?? TOOL_FALLBACK, name), tone: "story" };
    case "compose":
      return { text: fill(COMPOSE, name), tone: "story" };
    case "retry": {
      // detail：`n/max 等待毫秒 原因`
      const [attempt, delayMs, ...reason] = detail.split(" ");
      const seconds = Math.max(1, Math.round(Number(delayMs) / 1000));
      const cause = reason.join(" ") || "请求失败";
      return {
        text: cause + "，" + String(seconds) + " 秒后第 " + attempt + " 次重试",
        tone: "status",
      };
    }
    case "error":
      return { text: "回复失败：" + (detail || "未知错误"), tone: "error" };
    default:
      return null;
  }
}
