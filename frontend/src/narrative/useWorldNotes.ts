import { useRef, useState } from "react";

/**
 * 世界注记：只做前后两次 world-state 事件的 health / location 差异。
 *
 * 第一次收到 world-state 时没有上一次，不生成注记。
 * 时间标记用收到事件的真实时间，不用轮次 —— 轮次后端没有可靠数据。
 */

export interface WorldNote {
  id: string;
  /** 角色名。 */
  characterName: string;
  /** 变化描述，例如「受伤」「从 酒馆 · 大厅 移到 后院」。 */
  description: string;
  /** 收到事件的真实时间。 */
  at: number;
}

export interface CharacterSnapshot {
  name: string;
  health: string;
  location: string;
}

/** 从一个 world-state 事件里取出每个角色的 health / location。 */
export function snapshotFromWorldState(world: {
  characters?: { name: string; health?: string; location?: string }[];
}): Map<string, CharacterSnapshot> {
  const out = new Map<string, CharacterSnapshot>();
  for (const c of world.characters ?? []) {
    out.set(c.name, {
      name: c.name,
      health: c.health ?? "",
      location: c.location ?? "",
    });
  }
  return out;
}

/**
 * 比较两次快照，产出注记。
 *
 * 只对 health / location 有变化的角色生成。第一次（没有上一次）返回空。
 */
export function diffSnapshots(
  previous: Map<string, CharacterSnapshot> | null,
  current: Map<string, CharacterSnapshot>,
  now: number,
): WorldNote[] {
  if (previous === null) return [];

  const notes: WorldNote[] = [];
  for (const [name, curr] of current) {
    const prev = previous.get(name);
    if (!prev) continue;
    if (prev.health !== curr.health) {
      notes.push({
        id: `note_health_${name}_${now}`,
        characterName: name,
        description: curr.health,
        at: now,
      });
    }
    if (prev.location !== curr.location && curr.location) {
      notes.push({
        id: `note_loc_${name}_${now}`,
        characterName: name,
        description: `从 ${prev.location || "别处"} 移到 ${curr.location}`,
        at: now,
      });
    }
  }
  return notes;
}

/** 持有上一次快照，产出注记列表。 */
export function useWorldNotes() {
  const previousRef = useRef<Map<string, CharacterSnapshot> | null>(null);
  const [notes, setNotes] = useState<WorldNote[]>([]);

  const observe = (world: { characters?: { name: string; health?: string; location?: string }[] }) => {
    const current = snapshotFromWorldState(world);
    const fresh = diffSnapshots(previousRef.current, current, Date.now());
    previousRef.current = current;
    if (fresh.length > 0) {
      setNotes((prev) => [...prev, ...fresh]);
    }
  };

  return { notes, observe };
}
