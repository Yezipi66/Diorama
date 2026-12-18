/**
 * 通知类命令：只改世界状态、不产生台词（`/move` `/heal` …）。
 *
 * 它们不是玩家说的话，所以发送后**不画玩家气泡**；回执由后端写成 `@cmd` +
 * 裸文字行，宿主画成通知小字。名单与后端 `slash::NOTICE_COMMANDS` 同一份，
 * 改一边要改另一边（`notice.test.ts` 钉住）。
 *
 * 不在名单里：`/retry` `/continue` `/edit` `/as`（产生台词，有自己的回显）、
 * `/status`（输出是世界状态块，喂给侧栏）。
 */
export const NOTICE_COMMANDS = [
  "move",
  "heal",
  "set",
  "allow",
  "follow",
  "unfollow",
  "reside",
  "unreside",
  "manifest",
  "hide",
  "map",
  "pending",
  "approve",
  "reject",
  "state",
  "lore",
] as const;

/** 这一行是不是通知类命令。 */
export function isNoticeCommand(text: string): boolean {
  const match = /^\/(\S+)/.exec(text.trim());
  return match !== null && (NOTICE_COMMANDS as readonly string[]).includes(match[1]);
}
