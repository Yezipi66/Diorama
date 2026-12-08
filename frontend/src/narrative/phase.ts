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

/**
 * 故事里的进度一律用「我」：这是说话角色自己的动作，名字已经画在旁边。
 * 说到别人（打量某人）时，按那个人卡上的性别用他、她或 TA。
 *
 * 开场那句按说话角色的性别分组。
 */
const OPENERS: Record<string, string[]> = {
  female: ["我轻轻抬起眼…", "我微微侧过头…", "我抿了抿唇…"],
  male: ["我沉默了片刻…", "我略一沉吟…", "我缓缓抬起眼…"],
  neutral: ["我停顿了一下…", "我若有所思…", "我正要开口…"],
};

/** 工具名到故事里的动作。`{them}` 换成对方的人称。没列出的工具用 `TOOL_FALLBACK`。 */
const TOOL_PHRASES: Record<string, string> = {
  perceive_nearby: "我环顾四周…",
  observe_target: "我打量着{them}…",
  listen_to: "我侧耳细听…",
  get_own_state: "我理了理思绪…",
  get_own_card: "我理了理思绪…",
  recall_memories: "我在回想往事…",
  recall_world_lorebook: "我想起世间的旧闻…",
  mark_for_memory: "我把此刻默默记下…",
  write_own_memory: "我把此刻默默记下…",
  set_own_position: "我挪了挪位置…",
  reconsider_the_world: "我重新打量周遭…",
};
const TOOL_FALLBACK = "我留意着周遭…";
const RECALL = "我在回想往事…";
const COMPOSE = "我正要开口…";

/** 对方的人称：卡上的性别；不知道是谁就说「对方」。 */
const PRONOUNS: Record<string, string> = { female: "她", male: "他", neutral: "TA" };

function pronoun(gender: string | undefined): string {
  return (gender && PRONOUNS[gender]) || "对方";
}

/** 开场句的挑选：`pick` 给 [0,1) 的数，测试里传定值。 */
export function phaseView(
  event: SpeakerPhaseEvent,
  pick: () => number = Math.random,
): PhaseView | null {
  const detail = event.detail ?? "";
  switch (event.kind) {
    case "start": {
      const pool = OPENERS[event.gender] ?? OPENERS.neutral;
      const index = Math.min(pool.length - 1, Math.floor(pick() * pool.length));
      return { text: pool[index], tone: "story" };
    }
    case "recall":
      return { text: RECALL, tone: "story" };
    case "tool": {
      // detail：`工具名 [对方性别]`
      const [tool, targetGender] = detail.trim().split(/\s+/);
      const pattern = TOOL_PHRASES[tool] ?? TOOL_FALLBACK;
      return { text: pattern.split("{them}").join(pronoun(targetGender)), tone: "story" };
    }
    case "compose":
      return { text: COMPOSE, tone: "story" };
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
