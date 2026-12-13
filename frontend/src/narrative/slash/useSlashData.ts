import { useEffect, useState } from "react";
import {
  getSceneTree,
  getSessionRoster,
  listPendingChanges,
  type PendingMapChangeDto,
  type SessionRosterEntryDto,
} from "../../api";
import type { SceneTreeDto } from "../../types/SceneTreeDto";
import type { SlashArgMeta } from "../../api";

export interface SlashData {
  roster: SessionRosterEntryDto[];
  scenes: SceneTreeDto | null;
  pending: PendingMapChangeDto[];
}

/**
 * 参数候选要的数据：名册、场景树、待审批变更。
 *
 * 按需取：参数位换了类型或换了命令才重读一次 —— `/move` 之后位置变了，下次
 * 打开候选就该是新的。取不到就是空列表，候选退回「只提示用法」。
 */
export function useSlashData(
  sessionId: string | null | undefined,
  kind: SlashArgMeta["kind"] | null,
  commandKey: string | null,
): SlashData {
  const [roster, setRoster] = useState<SessionRosterEntryDto[]>([]);
  const [scenes, setScenes] = useState<SceneTreeDto | null>(null);
  const [pending, setPending] = useState<PendingMapChangeDto[]>([]);

  useEffect(() => {
    if (!kind || !commandKey) return;
    let cancelled = false;
    if ((kind === "character" || kind === "player") && sessionId) {
      void getSessionRoster(sessionId)
        .then((rows) => !cancelled && setRoster(rows))
        .catch(() => {});
    }
    if (kind === "location") {
      void getSceneTree(sessionId ?? null)
        .then((tree) => !cancelled && setScenes(tree))
        .catch(() => {});
      if (sessionId) {
        void getSessionRoster(sessionId)
          .then((rows) => !cancelled && setRoster(rows))
          .catch(() => {});
      }
    }
    if (kind === "map_change") {
      void listPendingChanges()
        .then((rows) => !cancelled && setPending(rows))
        .catch(() => {});
    }
    return () => {
      cancelled = true;
    };
  }, [sessionId, kind, commandKey]);

  return { roster, scenes, pending };
}
