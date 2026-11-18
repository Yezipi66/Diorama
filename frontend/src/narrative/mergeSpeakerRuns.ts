import type { Message } from "../types/Message";
import { sceneShiftBetween, type SceneShiftPair } from "./SceneShift";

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

/** 一段叙事：左侧竖条（cue rail）+ 可选的场景行 + 若干发言容器。 */
export interface StreamSection {
  key: string;
  /** 场景路径；空字符串则不显示组头。 */
  sceneAtStart: string;
  /**
   * 本节第一条消息之前要显示的换场行，形如「由 A 切换至 B」。
   *
   * `null` = 不显示。跨轮组的那一处由它承载：一组的最后一条与下一组的
   * 第一条相邻，分组边界不该把地点变化吞掉。
   */
  sceneShiftAtStart: SceneShiftPair | null;
  runs: SpeakerRun[];
}

/**
 * 把按 turn 分好的节合成渲染节：一个角色的连续发言**跨节**也只画一个名牌。
 *
 * 为什么需要跨节合并：实时流里的分组数据可能是一份**中途快照** —— 开局时查
 * 一次 `group_turns`，若那时第一条回复已经落库，那份快照里有它、没有后面的，
 * 于是同一段连续发言被切成「有名分的节」和「未分组尾节」两截，界面上就出现
 * 两个名牌（owner 实测到过：鬼差连着三条回复，窗口里出现两个「鬼差」头）。
 * 分组是**组织**信息，不该决定「谁在连续说话」—— 那件事只看说话人。
 *
 * 唯一不合并的情况：下一节带**场景行**。场景变了就是真的断开了，把它的发言
 * 搬进上一节会让场景行不知该挂在哪里。
 */
export function buildStreamSections(
  groups: { groupId: string; sceneAtStart: string; messages: Message[] }[],
): StreamSection[] {
  const sections: StreamSection[] = [];

  for (const group of groups) {
    let runs = mergeSpeakerRuns(group.messages);

    const previous = sections[sections.length - 1];
    const carried = previous?.runs[previous.runs.length - 1];
    const head = runs[0];
    if (
      carried &&
      head &&
      group.sceneAtStart.trim() === "" &&
      head.speakerId !== null &&
      head.speakerId === carried.speakerId
    ) {
      carried.messages.push(...head.messages);
      runs = runs.slice(1);
    }

    sections.push({
      key: group.groupId,
      sceneAtStart: group.sceneAtStart,
      sceneShiftAtStart: null,
      runs,
    });
  }

  // 跨轮组的换场：按**渲染顺序**取上一节的最后一条与本节的第一条比较。
  // 空节（整节都被并进上一节）没有消息，跳过并沿用再上一条 —— 否则一次
  // 合并就会让后面的变化失去参照。
  let previousScene: string | undefined;
  for (const section of sections) {
    const first = section.runs[0]?.messages[0];
    section.sceneShiftAtStart = sceneShiftBetween(previousScene, first?.scene);

    const lastRun = section.runs[section.runs.length - 1];
    const last = lastRun?.messages[lastRun.messages.length - 1];
    if (last) previousScene = last.scene;
  }

  return sections;
}
