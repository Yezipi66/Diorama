import type { Message } from "../types/Message";

/** 后端 `group_turns` 的一组（snake_case 原样）。 */
export interface TurnGroupDto {
  group_id: string;
  user_turn_id: string | null;
  turn_ids: string[];
  scene_at_start: string;
  reply_count: number;
  round_index: number;
}

export interface TurnGroupData {
  groupId: string;
  sceneAtStart: string;
  messages: Message[];
}

/**
 * 把消息按 `group_turns` 的分组 join 起来。实时流和会话预览共用这一份。
 *
 * 分组为准，用 `turn_id` join；join 不上的消息进「未分组」尾组，组头留空 ——
 * 不丢也不编。
 *
 * # 尾组按到达顺序，不按 turn_id 归桶
 *
 * 所有者 2026-10-22 真机：「发的两句话还是会聚到一起」（#46）。
 *
 * 旧写法先把**所有**消息按 `turn_id ?? "__no_turn__"` 放进一个 Map，尾组再按
 * Map 的键序取出。乐观插入的用户句都没有 `turn_id`，于是**全部**落进同一个
 * `__no_turn__` 桶；而这个桶在第一句用户话时就建好了，排在所有角色回复的桶
 * 前面。结果：
 *
 * ```
 * 实际到达：user1 → A → user2 → B
 * 旧尾组：  user1, user2, A, B     （__no_turn__ 桶整个排前面）
 * ```
 *
 * `/retry` 之后会重读历史，每句都带 `turn_id`，所以又「好了」。
 *
 * 尾组本来就不是按轮次组织的东西，它唯一可信的顺序就是 `messages` 自己的顺序
 * （历史序 + 到达序）。所以尾组直接按 `messages` 顺序过滤，不经过桶。
 */
export function joinTurnGroups(
  messages: Message[],
  groups: TurnGroupDto[],
): TurnGroupData[] {
  if (messages.length === 0) return [];
  if (groups.length === 0) {
    // 没有分组数据时，整段作为一组渲染（组头留空）。
    return [{ groupId: "__ungrouped__", sceneAtStart: "", messages }];
  }

  // 只有带 turn_id 的消息才可能 join 进组；没有 id 的一律留在尾组原位。
  const byTurnId = new Map<string, Message[]>();
  for (const m of messages) {
    if (!m.turn_id) continue;
    const list = byTurnId.get(m.turn_id);
    if (list) list.push(m);
    else byTurnId.set(m.turn_id, [m]);
  }

  const consumed = new Set<string>();
  const result: TurnGroupData[] = groups.map((g) => {
    const ids = [g.user_turn_id, ...g.turn_ids].filter(
      (id): id is string => typeof id === "string" && id.length > 0,
    );
    const msgs: Message[] = [];
    for (const id of ids) {
      const found = byTurnId.get(id);
      if (found && !consumed.has(id)) {
        msgs.push(...found);
        consumed.add(id);
      }
    }
    return { groupId: g.group_id, sceneAtStart: g.scene_at_start ?? "", messages: msgs };
  });

  const leftovers = messages.filter((m) => !m.turn_id || !consumed.has(m.turn_id));
  if (leftovers.length > 0) {
    result.push({ groupId: "__ungrouped__", sceneAtStart: "", messages: leftovers });
  }

  return result;
}
