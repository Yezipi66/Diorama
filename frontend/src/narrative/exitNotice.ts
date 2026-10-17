import type { ChatExitEvent } from "../types/TauriEvents";

/**
 * 把「子进程结束了」这条事件写成一行给人看的说明。
 *
 * ⭐ Bilingual-ready：这里的每一句都是用户可见文案，将来要能换语言。
 *
 * 规则：
 * - 有退出码就报退出码，被信号杀死（`code` 为 null）就说信号 —— 不编一个 0，
 *   那是把「不知道」画成「正常退出」。
 * - stderr 尾巴只取最后几行：全贴上去会把界面淹掉，而用户需要的是最后那句
 *   错误，不是整篇日志。
 * - 没有任何 stderr 时不加空行：一句「已退出」就是全部事实。
 */

/** 显示 stderr 时最多带几行。 */
const TAIL_LINES_SHOWN = 3;

export function exitNotice(event: ChatExitEvent): string {
  const cause =
    event.code == null ? "被信号终止" : `退出码 ${event.code}`;
  const head = `对话进程已结束（${cause}）。`;

  const tail = (event.stderr_tail ?? []).slice(-TAIL_LINES_SHOWN);
  if (tail.length === 0) return head;

  return `${head}\n${tail.join("\n")}`;
}
