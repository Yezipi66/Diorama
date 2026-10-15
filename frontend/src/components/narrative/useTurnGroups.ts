import { useState, useEffect, useMemo } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Message } from "../../types/Message";

export interface TurnGroup {
  groupId: string;
  userTurnId: string | null;
  turnIds: string[];
  sceneAtStart: string;
  replyCount: number;
  roundIndex: number;
}

interface TurnGroupDto {
  group_id: string;
  user_turn_id: string | null;
  turn_ids: string[];
  scene_at_start: string;
  reply_count: number;
  round_index: number;
}

export interface GroupedTurns {
  groups: {
    group: TurnGroup;
    messages: Message[];
  }[];
}

const FALLBACK_GROUP: TurnGroup = {
  groupId: "fallback",
  userTurnId: null,
  turnIds: [],
  sceneAtStart: "",
  replyCount: 0,
  roundIndex: 0,
};

function convertGroup(dto: TurnGroupDto): TurnGroup {
  return {
    groupId: dto.group_id,
    userTurnId: dto.user_turn_id,
    turnIds: dto.turn_ids,
    sceneAtStart: dto.scene_at_start,
    replyCount: dto.reply_count,
    roundIndex: dto.round_index,
  };
}

export function useTurnGroups(messages: Message[]): { data: GroupedTurns; loading: boolean } {
  const [rawGroups, setRawGroups] = useState<TurnGroup[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);

    async function fetchGroups() {
      try {
        const groupDtos = await invoke<TurnGroupDto[]>("group_turns", { limit: 50 });
        if (!cancelled) {
          setRawGroups(groupDtos.map(convertGroup));
        }
      } catch {
        // 无后端时保持空数据
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    }

    fetchGroups();
    return () => { cancelled = true; };
  }, [messages.length]);

  const groups = useMemo(() => {
    if (messages.length === 0) return [];

    if (rawGroups.length === 0) {
      return [{ group: FALLBACK_GROUP, messages }];
    }

    const result: { group: TurnGroup; messages: Message[] }[] = [];
    let currentMessages: Message[] = [];
    let groupIndex = 0;

    for (const m of messages) {
      if (m.role === "user" && currentMessages.length > 0 && groupIndex < rawGroups.length) {
        result.push({ group: rawGroups[groupIndex], messages: currentMessages });
        currentMessages = [];
        groupIndex++;
      }
      currentMessages.push(m);
    }

    if (currentMessages.length > 0) {
      const group = groupIndex < rawGroups.length ? rawGroups[groupIndex] : rawGroups[rawGroups.length - 1];
      result.push({ group, messages: currentMessages });
    }

    return result;
  }, [messages, rawGroups]);

  return { data: { groups }, loading };
}
