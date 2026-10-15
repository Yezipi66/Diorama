import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Message } from "../../types/Message";

interface VisibilityEntry {
  turn_id: string;
  character_id: string;
  verdict: string;
}

export type VisibilityMap = Map<string, Map<string, string>>;

// ⭐ Bilingual-ready
export function useVisibilityMap(messages: Message[]): { map: VisibilityMap; loading: boolean } {
  const [map, setMap] = useState<VisibilityMap>(new Map());
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);

    const turnIds = messages
      .map((m) => m.turn_id)
      .filter((id): id is string => id != null);

    if (turnIds.length === 0) {
      setMap(new Map());
      setLoading(false);
      return;
    }

    async function fetchVisibility() {
      try {
        const entries = await invoke<VisibilityEntry[]>("get_visibility_map", { turnIds });
        if (!cancelled) {
          const newMap: VisibilityMap = new Map();
          for (const entry of entries) {
            if (!newMap.has(entry.turn_id)) {
              newMap.set(entry.turn_id, new Map());
            }
            newMap.get(entry.turn_id)!.set(entry.character_id, entry.verdict);
          }
          setMap(newMap);
        }
      } catch {
        // 无后端时保持空数据
      } finally {
        if (!cancelled) {
          setLoading(false);
        }
      }
    }

    fetchVisibility();
    return () => { cancelled = true; };
  }, [messages]);

  return { map, loading };
}
