import type { Message } from "../types/Message";

/**
 * 把「同一个角色的连续发言」并成一个容器。
 *
 * #6 第 6 条：截图里苏晚从 `*海风卷着潮气扑进来…*` 到 `*海风从门缝挤进来…*`
 * 是两条 turn（`T-1778`/`T-1779`），界面上却出现两个「苏晚」头。owner 的
 * 裁决是「同一角色连续发言应包在一个容器里」。
 *
 * 边界按**说话人**算，不按轮次：中间出现别的角色或用户发言就断开。两条不同
 * turn 只要紧挨着且是同一个人说，就合成一个容器 —— 用户读到的是一段连续
 * 的话，不是两条数据库记录。
 *
 * 判据是 `character_id`（说话人 id），不是名字：角色卡查不到名字时
 * `character_id` 有值而 `characterName` 为 null，用名字判会把同一个人的
 * 连续发言拆成两个容器（一个「未知角色」一个「未知角色」）。
 *
 * 用户发言（`character_id` 为 null）自己成一段，也不与任何人合并。
 */

export interface SpeakerRun {
  /** 容器 key：第一段发言的消息 id（稳定，且与渲染顺序一致）。 */
  key: string;
  /** 说话人 id；用户发言为 null。 */
  speakerId: string | null;
  messages: Message[];
}

export function mergeSpeakerRuns(messages: Message[]): SpeakerRun[] {
  const runs: SpeakerRun[] = [];

  for (const message of messages) {
    const speakerId = message.character_id ?? null;
    const last = runs[runs.length - 1];

    // 用户发言与系统行永远自成一段：这一条规则只关心「同一个角色连续说话」，
    // 而把两条用户输入并进一个容器并不能让它们读起来更连贯。
    if (speakerId !== null && last && last.speakerId === speakerId) {
      last.messages.push(message);
      continue;
    }

    runs.push({ key: message.id, speakerId, messages: [message] });
  }

  return runs;
}
